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

#pragma once

#ifndef __ANDROID__

#include "render/scene_renderer.h"
#include "utils/thread_safe.h"
#include "vk/allocation.h"

#include <array>
#include <chrono>
#include <cstdint>
#include <glm/gtc/quaternion.hpp>
#include <optional>
#include <sys/types.h>
#include <vector>
#include <vulkan/vulkan_raii.hpp>

// Reads the PICO 4 room view's NV12 camera frames from the driver's shared memory and uploads the
// newest one to a Vulkan texture. Also keeps the producer's heartbeat alive so the camera streams
// only while the shell is showing it.
class roomview
{
public:
	roomview(vk::raii::Device & device, thread_safe<vk::raii::Queue> & queue, uint32_t queue_family_index);
	~roomview();

	roomview(const roomview &) = delete;
	roomview & operator=(const roomview &) = delete;

	// Records the head orientation at a predicted display time, so a camera frame can be placed at
	// the orientation it was captured with. Call once per rendered frame, before update().
	void record_view_pose(int64_t time_ns, glm::quat orientation);

	// Enables or disables the camera background. Disabling it stops the producer heartbeat, so the
	// camera driver stops streaming instead of converting frames nobody displays.
	void set_enabled(bool value);

	// Refreshes the producer heartbeat and copies the newest frame, if any.
	void update();

	// The camera image to draw, if a fresh frame is available.
	std::optional<roomview_background> background() const;

private:
	vk::raii::Device & device;
	thread_safe<vk::raii::Queue> & queue;
	uint32_t queue_family_index;

	vk::raii::CommandPool command_pool;
	vk::raii::CommandBuffers command_buffers;
	vk::raii::Fence fence;
	vk::raii::Sampler sampler;

	buffer_allocation staging;
	image_allocation luma_image;
	image_allocation chroma_image;
	vk::raii::ImageView luma_image_view = nullptr;
	vk::raii::ImageView chroma_image_view = nullptr;
	vk::ImageLayout image_layout = vk::ImageLayout::eUndefined;
	uint32_t image_width = 0;
	uint32_t image_height = 0;

	void * mapped = nullptr;
	dev_t mapped_dev = 0;
	ino_t mapped_ino = 0;
	std::chrono::steady_clock::time_point next_open{};
	std::chrono::steady_clock::time_point last_stat{};
	std::chrono::steady_clock::time_point last_frame{};

	uint64_t last_frames_written = 0;
	uint32_t last_generation = 0;

	std::vector<uint8_t> pixels;

	// The last few hundred milliseconds of view orientations, for placing camera frames at their
	// exposure time. A ring so recording allocates nothing.
	static constexpr size_t view_history_capacity = 256;
	struct view_sample
	{
		int64_t time_ns = 0;
		glm::quat orientation{1, 0, 0, 0};
	};
	std::array<view_sample, view_history_capacity> view_history;
	size_t view_history_count = 0;
	size_t view_history_next = 0;

	std::optional<glm::quat> orientation_at(int64_t time_ns) const;

	// Yaw between the driver's raw tracking space and the client's reference space, learned from
	// the view history. The driver's own pose at the exposure is smooth, so only this constant
	// offset is taken from the history.
	float yaw_offset = 0.0f;
	bool yaw_offset_valid = false;

	roomview_background params;
	bool background_enabled = true;
	bool valid = false;
	bool announced = false;
	bool announced_unavailable = false;

	bool ensure_mapped();
	void unmap();
	void upload();
};

#endif // __ANDROID__
