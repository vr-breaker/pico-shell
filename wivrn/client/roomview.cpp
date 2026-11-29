/*
 * WiVRn VR streaming
 * Copyright (C) 2026  Frame Shell contributors
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 */

#include "roomview.h"

#ifndef __ANDROID__

#include <atomic>
#include <cerrno>
#include <cmath>
#include <cstring>
#include <fcntl.h>
#include <glm/mat3x3.hpp>
#include <glm/vec3.hpp>
#include <glm/vec4.hpp>
#include <spdlog/spdlog.h>
#include <stdexcept>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

namespace
{
// The layout of /dev/shm/pico4-roomview, see system/packages/phoenix/pico4-monado/pico4_roomview.h.
// The producer is either SteamVR's pico4-roomview (as the session user) or the Monado PICO 4
// driver (as root, group video). Both write the same fixed-size NV12 image.
constexpr const char * path = "/dev/shm/pico4-roomview";
constexpr uint64_t magic = 0x32575652344f4350ull; // "PCO4RVW2"
constexpr uint32_t version = 2;
constexpr uint32_t format_nv12 = 1;
constexpr uint32_t rgb_width = 1164;
constexpr uint32_t rgb_height = 874;
constexpr size_t pixel_bytes = size_t(rgb_width) * rgb_height * 3 / 2;
constexpr int ring_frames = 4;
constexpr int64_t producer_timeout_ns = 2'000'000'000ll;

struct frame
{
	uint64_t sequence;
	int64_t timestamp_ns;
	uint32_t exposure_us;
	uint32_t pose_valid;
	double tracking_from_head[12];
	uint8_t pixels[pixel_bytes];
};

struct header
{
	uint64_t magic;
	uint32_t version;
	uint32_t generation;
	uint32_t width;
	uint32_t height;
	double fx[2];
	double fy[2];
	double cx[2];
	double cy[2];
	double k[2][4];
	double camera_to_head[2][12];
	int64_t producer_ns;
	uint32_t requested;
	uint32_t format;
	uint64_t frames_written;
	frame frames[ring_frames];
};

static_assert(sizeof(frame) == 120 + pixel_bytes + (8 - (120 + pixel_bytes) % 8) % 8);
static_assert(sizeof(header) == 368 + ring_frames * sizeof(frame));

int64_t monotonic_ns()
{
	timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return int64_t(ts.tv_sec) * 1'000'000'000ll + ts.tv_nsec;
}
} // namespace

roomview::roomview(vk::raii::Device & device, thread_safe<vk::raii::Queue> & queue, uint32_t queue_family_index) :
        device(device),
        queue(queue),
        queue_family_index(queue_family_index),
        command_pool(device,
                     vk::CommandPoolCreateInfo{
                             .flags = vk::CommandPoolCreateFlagBits::eResetCommandBuffer,
                             .queueFamilyIndex = queue_family_index,
                     }),
        command_buffers(device,
                        vk::CommandBufferAllocateInfo{
                                .commandPool = *command_pool,
                                .level = vk::CommandBufferLevel::ePrimary,
                                .commandBufferCount = 1,
                        }),
        fence(device, vk::FenceCreateInfo{.flags = vk::FenceCreateFlagBits::eSignaled}),
        sampler(device,
                vk::SamplerCreateInfo{
                        .magFilter = vk::Filter::eLinear,
                        .minFilter = vk::Filter::eLinear,
                        .mipmapMode = vk::SamplerMipmapMode::eNearest,
                        .addressModeU = vk::SamplerAddressMode::eClampToEdge,
                        .addressModeV = vk::SamplerAddressMode::eClampToEdge,
                        .minLod = 0,
                        .maxLod = 0,
                }),
        pixels(pixel_bytes)
{
}

roomview::~roomview()
{
	unmap();
}

void roomview::unmap()
{
	if (mapped)
	{
		munmap(mapped, sizeof(header));
		mapped = nullptr;
	}
}

bool roomview::ensure_mapped()
{
	const auto now = std::chrono::steady_clock::now();

	if (mapped)
	{
		// The runtime may have replaced the file (a restart), leaving us on the old inode.
		if (now - last_stat > std::chrono::seconds(1))
		{
			last_stat = now;
			struct stat st;
			if (stat(path, &st) != 0 or st.st_dev != mapped_dev or st.st_ino != mapped_ino)
				unmap();
		}
	}

	if (mapped)
		return true;

	if (now < next_open)
		return false;

	int fd = open(path, O_RDWR | O_CLOEXEC);
	if (fd < 0)
	{
		next_open = now + std::chrono::seconds(2);
		return false;
	}

	struct stat st;
	if (fstat(fd, &st) != 0 or size_t(st.st_size) < sizeof(header))
	{
		close(fd);
		next_open = now + std::chrono::seconds(2);
		return false;
	}

	void * mapping = mmap(nullptr, sizeof(header), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	close(fd);
	if (mapping == MAP_FAILED)
	{
		next_open = now + std::chrono::seconds(2);
		return false;
	}

	mapped = mapping;
	mapped_dev = st.st_dev;
	mapped_ino = st.st_ino;
	last_frames_written = 0;
	last_generation = 0;
	valid = false;
	announced = false;
	announced_unavailable = false;
	last_frame = {};

	return true;
}

void roomview::set_enabled(bool value)
{
	if (value == background_enabled)
		return;

	background_enabled = value;
	if (not background_enabled)
	{
		valid = false;
		// The producer stops converting once requested is clear; the camera driver then stops
		// streaming after its own timeout.
		if (mapped)
		{
			header & h = *static_cast<header *>(mapped);
			std::atomic_ref<uint32_t>(h.requested).store(0, std::memory_order_release);
		}
		spdlog::info("Room view: camera background off");
	}
	else
	{
		spdlog::info("Room view: camera background on");
	}
}

void roomview::update()
{
	if (not background_enabled)
	{
		valid = false;
		if (mapped)
		{
			header & h = *static_cast<header *>(mapped);
			std::atomic_ref<uint32_t>(h.requested).store(0, std::memory_order_release);
		}
		return;
	}

	if (not ensure_mapped())
	{
		valid = false;
		return;
	}

	header & h = *static_cast<header *>(mapped);

	if (std::atomic_ref<uint64_t>(h.magic).load(std::memory_order_acquire) != magic or
	    h.version != version or
	    h.format != format_nv12 or
	    h.width != rgb_width or
	    h.height != rgb_height)
	{
		valid = false;
		if (not announced_unavailable)
		{
			announced_unavailable = true;
			spdlog::info("Room view: no NV12 camera frames yet");
		}
		return;
	}

	// The producer only converts while this stays fresh (2 s) and requested is set.
	std::atomic_ref<int64_t>(h.producer_ns).store(monotonic_ns(), std::memory_order_release);
	std::atomic_ref<uint32_t>(h.requested).store(1, std::memory_order_release);

	const uint64_t written = std::atomic_ref<uint64_t>(h.frames_written).load(std::memory_order_acquire);

	if (written != 0 and written != last_frames_written)
	{
		frame & f = h.frames[(written - 1) % ring_frames];
		const uint64_t sequence = std::atomic_ref<uint64_t>(f.sequence).load(std::memory_order_acquire);

		if (sequence != 0)
		{
			std::memcpy(pixels.data(), f.pixels, pixel_bytes);
			const int64_t capture_time_ns = f.timestamp_ns;

			std::atomic_thread_fence(std::memory_order_acquire);

			if (std::atomic_ref<uint64_t>(f.sequence).load(std::memory_order_relaxed) == sequence)
			{
				last_frames_written = written;
				last_frame = std::chrono::steady_clock::now();

				// The driver's tracking_from_head is the head orientation at the frame's mid-exposure
				// in SteamVR's raw tracking space. The client's reference space is that space
				// recentred in yaw by Monado's space overseer, so the driver's pose is smooth but
				// off by a constant yaw. Learn that yaw from the view history and apply it to the
				// driver's pose, rather than taking the whole rotation from the history: the
				// history is in the right space, but its predicted poses make the image jitter.
				glm::mat3 tracking_from_head(1);
				const bool have_tracking = f.pose_valid != 0;
				if (have_tracking)
				{
					const double * m = f.tracking_from_head;
					// tracking_from_head is row-major; glm::mat3 takes its columns.
					tracking_from_head = glm::mat3{
					        glm::vec3(m[0], m[4], m[8]),
					        glm::vec3(m[1], m[5], m[9]),
					        glm::vec3(m[2], m[6], m[10]),
					};
				}

				const auto view_at_capture = orientation_at(capture_time_ns);
				if (have_tracking and view_at_capture)
				{
					const glm::mat3 relative =
					        glm::mat3_cast(*view_at_capture) * glm::transpose(tracking_from_head);
					const float yaw = std::atan2(relative[2][0], relative[0][0]);
					if (not yaw_offset_valid)
					{
						yaw_offset = yaw;
						yaw_offset_valid = true;
						spdlog::info("Room view: tracking-space yaw offset {:.1f} deg", yaw * 57.2957795f);
					}
					else
					{
						constexpr float pi = 3.14159265358979323846f;
						float delta = yaw - yaw_offset;
						while (delta > pi)
							delta -= 2.0f * pi;
						while (delta < -pi)
							delta += 2.0f * pi;
						yaw_offset += 0.05f * delta;
					}
				}

				if (have_tracking)
				{
					const float c = std::cos(yaw_offset);
					const float s = std::sin(yaw_offset);
					// Raw tracking space -> the client's reference space.
					const glm::mat3 yaw_rotation{
					        glm::vec3(c, 0, -s),
					        glm::vec3(0, 1, 0),
					        glm::vec3(s, 0, c),
					};
					params.capture_orientation = glm::quat_cast(yaw_rotation * tracking_from_head);
					params.capture_orientation_valid = true;
				}
				else if (view_at_capture)
				{
					params.capture_orientation = *view_at_capture;
					params.capture_orientation_valid = true;
				}
				else
				{
					params.capture_orientation_valid = false;
				}

				const double * m = h.camera_to_head[0];
				params.image_width = h.width;
				params.image_height = h.height;
				params.fx = h.fx[0];
				params.fy = h.fy[0];
				params.cx = h.cx[0];
				params.cy = h.cy[0];
				for (int i = 0; i < 4; i++)
					params.k[i] = h.k[0][i];
				// camera_to_head is row-major and maps the camera's OpenVR axes to the head's; the
				// shader needs the inverse rotation (the rotation is orthonormal).
				for (int column = 0; column < 3; column++)
					params.camera_from_head[column] = glm::vec4(m[column * 4 + 0], m[column * 4 + 1], m[column * 4 + 2], 0.0f);

				try
				{
					upload();
					valid = true;
				}
				catch (std::exception & e)
				{
					// Never take the shell down because the camera image could not be uploaded; drop the
					// mapping so that the next update starts over after a short delay.
					valid = false;
					unmap();
					next_open = std::chrono::steady_clock::now() + std::chrono::seconds(2);
					spdlog::warn("Room view: upload failed: {}", e.what());
				}

				if (not announced or last_generation != h.generation)
				{
					announced = true;
					announced_unavailable = false;
					last_generation = h.generation;
					spdlog::info("Room view: {}x{} NV12 camera frames, generation {}", h.width, h.height, h.generation);
				}
			}
		}
	}

	if (valid and std::chrono::steady_clock::now() - last_frame > std::chrono::seconds(2))
	{
		valid = false;
		spdlog::info("Room view: camera frames stopped");
	}
}

void roomview::record_view_pose(int64_t time_ns, glm::quat orientation)
{
	view_history[view_history_next] = {time_ns, orientation};
	view_history_next = (view_history_next + 1) % view_history_capacity;
	if (view_history_count < view_history_capacity)
		view_history_count++;
}

std::optional<glm::quat> roomview::orientation_at(int64_t time_ns) const
{
	if (view_history_count == 0)
		return std::nullopt;

	const size_t oldest = (view_history_next + view_history_capacity - view_history_count) % view_history_capacity;
	const view_sample * before = nullptr;
	const view_sample * after = nullptr;
	for (size_t i = 0; i < view_history_count; i++)
	{
		const view_sample & sample = view_history[(oldest + i) % view_history_capacity];
		if (sample.time_ns <= time_ns)
			before = &sample;
		if (sample.time_ns >= time_ns)
		{
			after = &sample;
			break;
		}
	}

	if (before != nullptr and after != nullptr and before->time_ns != after->time_ns)
	{
		const float alpha =
		        float(double(time_ns - before->time_ns) / double(after->time_ns - before->time_ns));
		return glm::normalize(glm::slerp(before->orientation, after->orientation, alpha));
	}
	if (before != nullptr)
		return before->orientation;
	if (after != nullptr)
		return after->orientation;
	return std::nullopt;
}

std::optional<roomview_background> roomview::background() const
{
	if (not background_enabled or not valid or not *luma_image_view or not *chroma_image_view)
		return std::nullopt;

	roomview_background result = params;
	result.luma_image_view = *luma_image_view;
	result.chroma_image_view = *chroma_image_view;
	result.sampler = *sampler;
	return result;
}

void roomview::upload()
{
	// The render thread must not wait for the previous copy: the GPU is shared
	// with the compositor and a camera frame arrives every 20 ms, so blocking on
	// the fence costs milliseconds of the frame budget. If the previous copy is
	// still in flight, drop this camera frame and let the next one through.
	if (fence.getStatus() != vk::Result::eSuccess)
		return;

	const uint32_t width = uint32_t(params.image_width);
	const uint32_t height = uint32_t(params.image_height);
	const uint32_t chroma_width = width / 2;
	const uint32_t chroma_height = height / 2;

	if (not luma_image or not chroma_image or image_width != width or image_height != height)
	{
		luma_image = image_allocation(
		        device,
		        vk::ImageCreateInfo{
		                .imageType = vk::ImageType::e2D,
		                .format = vk::Format::eR8Unorm,
		                .extent = {
		                        .width = width,
		                        .height = height,
		                        .depth = 1,
		                },
		                .mipLevels = 1,
		                .arrayLayers = 1,
		                .samples = vk::SampleCountFlagBits::e1,
		                .tiling = vk::ImageTiling::eOptimal,
		                .usage = vk::ImageUsageFlagBits::eSampled | vk::ImageUsageFlagBits::eTransferDst,
		                .sharingMode = vk::SharingMode::eExclusive,
		                .initialLayout = vk::ImageLayout::eUndefined,
		        },
		        VmaAllocationCreateInfo{
		                .usage = VMA_MEMORY_USAGE_AUTO,
		        },
		        "roomview luma image");

		chroma_image = image_allocation(
		        device,
		        vk::ImageCreateInfo{
		                .imageType = vk::ImageType::e2D,
		                .format = vk::Format::eR8G8Unorm,
		                .extent = {
		                        .width = chroma_width,
		                        .height = chroma_height,
		                        .depth = 1,
		                },
		                .mipLevels = 1,
		                .arrayLayers = 1,
		                .samples = vk::SampleCountFlagBits::e1,
		                .tiling = vk::ImageTiling::eOptimal,
		                .usage = vk::ImageUsageFlagBits::eSampled | vk::ImageUsageFlagBits::eTransferDst,
		                .sharingMode = vk::SharingMode::eExclusive,
		                .initialLayout = vk::ImageLayout::eUndefined,
		        },
		        VmaAllocationCreateInfo{
		                .usage = VMA_MEMORY_USAGE_AUTO,
		        },
		        "roomview chroma image");

		luma_image_view = vk::raii::ImageView(
		        device,
		        vk::ImageViewCreateInfo{
		                .image = luma_image,
		                .viewType = vk::ImageViewType::e2D,
		                .format = vk::Format::eR8Unorm,
		                .subresourceRange = {
		                        .aspectMask = vk::ImageAspectFlagBits::eColor,
		                        .baseMipLevel = 0,
		                        .levelCount = 1,
		                        .baseArrayLayer = 0,
		                        .layerCount = 1,
		                },
		        });

		chroma_image_view = vk::raii::ImageView(
		        device,
		        vk::ImageViewCreateInfo{
		                .image = chroma_image,
		                .viewType = vk::ImageViewType::e2D,
		                .format = vk::Format::eR8G8Unorm,
		                .subresourceRange = {
		                        .aspectMask = vk::ImageAspectFlagBits::eColor,
		                        .baseMipLevel = 0,
		                        .levelCount = 1,
		                        .baseArrayLayer = 0,
		                        .layerCount = 1,
		                },
		        });

		image_layout = vk::ImageLayout::eUndefined;
		image_width = width;
		image_height = height;
	}

	if (not staging)
	{
		staging = buffer_allocation(
		        device,
		        vk::BufferCreateInfo{
		                .size = pixel_bytes,
		                .usage = vk::BufferUsageFlagBits::eTransferSrc,
		        },
		        VmaAllocationCreateInfo{
		                .flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT,
		                .usage = VMA_MEMORY_USAGE_AUTO,
		        },
		        "roomview NV12 staging buffer");
	}

	void * staging_data = staging.map();
	std::memcpy(staging_data, pixels.data(), pixel_bytes);
	staging.unmap();

	vk::raii::CommandBuffer & cb = command_buffers[0];
	cb.reset();
	cb.begin(vk::CommandBufferBeginInfo{});

	const vk::ImageSubresourceRange subresource{
	        .aspectMask = vk::ImageAspectFlagBits::eColor,
	        .baseMipLevel = 0,
	        .levelCount = 1,
	        .baseArrayLayer = 0,
	        .layerCount = 1,
	};
	const vk::ImageSubresourceLayers subresource_layers{
	        .aspectMask = vk::ImageAspectFlagBits::eColor,
	        .mipLevel = 0,
	        .baseArrayLayer = 0,
	        .layerCount = 1,
	};

	const vk::PipelineStageFlags src_stage =
	        image_layout == vk::ImageLayout::eUndefined ? vk::PipelineStageFlagBits::eTopOfPipe : vk::PipelineStageFlagBits::eFragmentShader;

	vk::ImageMemoryBarrier barrier{
	        .srcAccessMask = image_layout == vk::ImageLayout::eUndefined ? vk::AccessFlagBits::eNone : vk::AccessFlagBits::eShaderRead,
	        .dstAccessMask = vk::AccessFlagBits::eTransferWrite,
	        .oldLayout = image_layout,
	        .newLayout = vk::ImageLayout::eTransferDstOptimal,
	        .image = static_cast<vk::Image>(luma_image),
	        .subresourceRange = subresource,
	};
	cb.pipelineBarrier(
	        src_stage,
	        vk::PipelineStageFlagBits::eTransfer,
	        vk::DependencyFlags{},
	        {},
	        {},
	        barrier);

	barrier.image = static_cast<vk::Image>(chroma_image);
	cb.pipelineBarrier(src_stage, vk::PipelineStageFlagBits::eTransfer, vk::DependencyFlags{}, {}, {}, barrier);

	cb.copyBufferToImage(
	        staging,
	        luma_image,
	        vk::ImageLayout::eTransferDstOptimal,
	        vk::BufferImageCopy{
	                .bufferOffset = 0,
	                .bufferRowLength = 0,
	                .bufferImageHeight = 0,
	                .imageSubresource = subresource_layers,
	                .imageOffset = {0, 0, 0},
	                .imageExtent = {
	                        .width = width,
	                        .height = height,
	                        .depth = 1,
	                },
	        });

	cb.copyBufferToImage(
	        staging,
	        chroma_image,
	        vk::ImageLayout::eTransferDstOptimal,
	        vk::BufferImageCopy{
	                .bufferOffset = vk::DeviceSize(width) * height,
	                .bufferRowLength = chroma_width,
	                .bufferImageHeight = 0,
	                .imageSubresource = subresource_layers,
	                .imageOffset = {0, 0, 0},
	                .imageExtent = {
	                        .width = chroma_width,
	                        .height = chroma_height,
	                        .depth = 1,
	                },
	        });

	barrier.srcAccessMask = vk::AccessFlagBits::eTransferWrite;
	barrier.dstAccessMask = vk::AccessFlagBits::eShaderRead;
	barrier.oldLayout = vk::ImageLayout::eTransferDstOptimal;
	barrier.newLayout = vk::ImageLayout::eShaderReadOnlyOptimal;

	barrier.image = static_cast<vk::Image>(luma_image);
	cb.pipelineBarrier(vk::PipelineStageFlagBits::eTransfer, vk::PipelineStageFlagBits::eFragmentShader, vk::DependencyFlags{}, {}, {}, barrier);

	barrier.image = static_cast<vk::Image>(chroma_image);
	cb.pipelineBarrier(vk::PipelineStageFlagBits::eTransfer, vk::PipelineStageFlagBits::eFragmentShader, vk::DependencyFlags{}, {}, {}, barrier);

	cb.end();

	vk::SubmitInfo submit_info;
	submit_info.setCommandBuffers(*cb);
	device.resetFences(*fence);
	queue.lock()->submit(submit_info, *fence);

	image_layout = vk::ImageLayout::eShaderReadOnlyOptimal;
}

#endif // __ANDROID__
