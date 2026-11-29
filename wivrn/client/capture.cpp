#include "capture.h"

#ifndef __ANDROID__

#include "application.h"
#include "frame_abi.h"
#include "linux/frame_shell.h"

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <condition_variable>
#include <cstring>
#include <deque>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <optional>
#include <signal.h>
#include <spawn.h>
#include <spdlog/spdlog.h>
#include <stb_image_write.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

extern char ** environ;

namespace capture
{
namespace
{
using clock = std::chrono::steady_clock;

constexpr const char * CAPTURE_DIR = "/tmp/pico4-capture";
constexpr const char * RECORD_FILE = "/tmp/pico4-capture/record";
constexpr const char * RECORD_META = "/tmp/pico4-capture/record.meta";
constexpr const char * STOP_FILE = "/tmp/pico4-capture/stop";
constexpr const char * FIFO_FILE = "/tmp/pico4-capture/frames.fifo";
constexpr const char * SCREENSHOT_FILE = "/tmp/pico4-capture/screenshot";
constexpr const char * SHOT_RAW = "/tmp/pico4-capture/screenshot.raw";
constexpr const char * SHOT_META = "/tmp/pico4-capture/screenshot.meta";

struct State
{
	std::mutex mutex;
	bool recording = false;
	bool screenshot_pending = false;
	bool stop_requested = false;
	bool stopping = false;
	bool running = true;

	uint64_t started_ns = 0;
	uint64_t last_elapsed_ms = 0;
	uint32_t width = 0;
	uint32_t height = 0;
	uint32_t out_width = 1920;
	uint32_t out_height = 1088;
	uint64_t max_seconds = 0;
	bool audio = true;
	uint32_t fps = 30;
	clock::time_point started{};
	clock::time_point last_publish{};
	clock::time_point screenshot_deadline{};

	pid_t encoder = 0;
	std::filesystem::path temp_path;
	std::filesystem::path final_path;
	std::string last_media_path;
	uint32_t generation = 0;

	std::mutex command_mutex;
	std::deque<std::string> commands;

	std::jthread control_thread;
	std::jthread screenshot_thread;
	std::optional<std::jthread> encoder_thread;
	int control_socket = -1;
};

State g;

uint64_t now_ns()
{
	timespec ts{};
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return uint64_t(ts.tv_sec) * 1000000000ull + uint64_t(ts.tv_nsec);
}

std::string timestamp()
{
	char buffer[64];
	std::time_t now = std::time(nullptr);
	tm tm{};
	localtime_r(&now, &tm);
	strftime(buffer, sizeof(buffer), "%Y-%m-%d_%H-%M-%S", &tm);
	return buffer;
}

std::filesystem::path media_directory(const char * kind)
{
	const char * home = getenv("HOME");
	std::filesystem::path dir = home ? home : "/home/steamos";
	dir /= kind;
	dir /= "FrameShell";
	std::error_code ec;
	std::filesystem::create_directories(dir, ec);
	return dir;
}

std::string unique_path(const std::filesystem::path & dir, const std::string & stem, const char * extension)
{
	std::filesystem::path path = dir / (stem + extension);
	for (int i = 2; std::filesystem::exists(path); ++i)
		path = dir / (stem + "-" + std::to_string(i) + extension);
	return path.string();
}

void publish(frame_capture_event event, const std::string & error = {})
{
	if (!frame_shell::enabled() || !frame_shell::api || !frame_shell::api->capture_state)
		return;

	std::scoped_lock lock(g.mutex);
	frame_capture_state state{};
	state.recording = g.recording;
	state.started_ns = g.started_ns;
	state.elapsed_ms = g.recording
	                           ? uint64_t(std::chrono::duration_cast<std::chrono::milliseconds>(clock::now() - g.started).count())
	                           : g.last_elapsed_ms;
	state.width = g.width;
	state.height = g.height;
	state.generation = ++g.generation;
	state.event = event;
	std::strncpy(state.path, g.last_media_path.c_str(), sizeof(state.path) - 1);
	std::strncpy(state.error, error.c_str(), sizeof(state.error) - 1);
	frame_shell::api->capture_state(&state);
}

void log_and_publish_error(const std::string & message)
{
	spdlog::error("Capture: {}", message);
	publish(FRAME_CAPTURE_ERROR, message);
}

void ensure_capture_dir()
{
	std::error_code ec;
	std::filesystem::create_directories(CAPTURE_DIR, ec);
	chmod(CAPTURE_DIR, 0777);
}

bool write_text(const char * path, const std::string & text)
{
	int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY | O_CLOEXEC, 0666);
	if (fd < 0)
		return false;
	bool ok = true;
	const char * p = text.data();
	size_t left = text.size();
	while (left > 0)
	{
		ssize_t n = write(fd, p, left);
		if (n < 0)
		{
			if (errno == EINTR)
				continue;
			ok = false;
			break;
		}
		p += n;
		left -= size_t(n);
	}
	close(fd);
	return ok;
}

std::optional<std::pair<uint32_t, uint32_t>> read_meta(const char * path)
{
	std::ifstream file(path);
	uint32_t width = 0, height = 0;
	if (!(file >> width >> height) || width == 0 || height == 0)
		return std::nullopt;
	return std::make_pair(width, height);
}

std::string ffmpeg_bitrate(uint32_t width)
{
	if (width >= 1440)
		return "35M";
	if (width >= 1080)
		return "20M";
	return "8M";
}

std::pair<uint32_t, uint32_t> output_size()
{
	return {g.out_width, g.out_height};
}

std::string default_monitor()
{
	FILE * file = popen("pactl get-default-sink 2>/dev/null", "r");
	if (file == nullptr)
		return {};
	char buffer[256];
	std::string sink;
	if (fgets(buffer, sizeof(buffer), file) != nullptr)
		sink = buffer;
	pclose(file);
	while (!sink.empty() && (sink.back() == '\n' || sink.back() == '\r' || sink.back() == ' '))
		sink.pop_back();
	if (sink.empty())
		return {};
	return sink + ".monitor";
}

bool spawn_encoder(uint32_t source_width, uint32_t source_height, uint32_t output_width, uint32_t output_height)
{
	const std::string input_size = std::to_string(source_width) + "x" + std::to_string(source_height);
	// Fit the compositor's full (square on the PICO 4) left eye into the
	// selected 16:9 frame without cropping the dashboard or FramePort windows;
	// the unused sides are black.
	const std::string scale = "scale=iw*min(" + std::to_string(output_width) +
	                          "/iw\\,(" + std::to_string(output_height) +
	                          ")/ih):ih*min(" + std::to_string(output_width) +
	                          "/iw\\,(" + std::to_string(output_height) +
	                          ")/ih):flags=bicubic,pad=" + std::to_string(output_width) +
	                          ":" + std::to_string(output_height) +
	                          ":(ow-iw)/2:(oh-ih)/2,format=nv12";
	std::vector<std::string> args = {
	        "/usr/bin/ffmpeg",
	        "-hide_banner",
	        "-loglevel", "error",
	        "-f", "rawvideo",
	        "-pixel_format", "rgba",
	        "-video_size", input_size,
	        "-framerate", std::to_string(g.fps),
	        "-i", FIFO_FILE,
	};
	std::string monitor;
	if (g.audio)
	{
		monitor = default_monitor();
		if (monitor.empty())
		{
			spdlog::warn("Capture: no default speaker monitor, recording video only");
		}
		else
		{
			args.push_back("-f");
			args.push_back("pulse");
			args.push_back("-i");
			args.push_back(monitor);
		}
	}
	args.push_back("-vf");
	args.push_back(scale);
	args.push_back("-c:v");
	args.push_back("h264_v4l2m2m");
	args.push_back("-b:v");
	args.push_back(ffmpeg_bitrate(output_width));
	args.push_back("-g");
	args.push_back("60");
	args.push_back("-bf");
	args.push_back("0");
	if (!monitor.empty())
	{
		args.push_back("-map");
		args.push_back("0:v:0");
		args.push_back("-map");
		args.push_back("1:a:0");
		args.push_back("-c:a");
		args.push_back("aac");
		args.push_back("-b:a");
		args.push_back("192k");
		args.push_back("-shortest");
	}
	else
	{
		args.push_back("-an");
	}
	args.push_back("-movflags");
	args.push_back("+faststart");
	if (g.max_seconds)
	{
		args.push_back("-t");
		args.push_back(std::to_string(g.max_seconds));
	}
	args.push_back("-y");
	args.push_back(g.temp_path.string());

	std::vector<char *> argv;
	argv.reserve(args.size() + 1);
	for (auto & arg: args)
		argv.push_back(arg.data());
	argv.push_back(nullptr);

	posix_spawn_file_actions_t actions;
	posix_spawn_file_actions_init(&actions);
	pid_t pid = 0;
	int error = posix_spawn(&pid, "/usr/bin/ffmpeg", &actions, nullptr, argv.data(), environ);
	posix_spawn_file_actions_destroy(&actions);
	if (error != 0)
	{
		log_and_publish_error("recording: cannot start ffmpeg: " + std::string(strerror(error)));
		return false;
	}
	g.encoder = pid;
	spdlog::info("Capture: encoder started, {} -> {}x{}", input_size, output_width, output_height);
	return true;
}

void finalize_recording()
{
	int status = 0;
	if (g.encoder > 0)
	{
		waitpid(g.encoder, &status, 0);
		g.encoder = 0;
	}
	if (status == 0 && !g.temp_path.empty())
	{
		std::error_code ec;
		std::filesystem::rename(g.temp_path, g.final_path, ec);
		if (ec)
		{
			log_and_publish_error("recording: cannot rename " + g.temp_path.string() + ": " + ec.message());
		}
		else
		{
			g.last_media_path = g.final_path;
			spdlog::info("Capture: recording saved to {}", g.final_path.native());
			publish(FRAME_CAPTURE_RECORD_STOP);
		}
	}
	else
	{
		std::error_code ec;
		std::filesystem::remove(g.temp_path, ec);
		log_and_publish_error("recording: encoder exited with " + std::to_string(status));
	}
	g.temp_path.clear();
	g.final_path.clear();
	g.stop_requested = false;
	g.stopping = false;
}

void encoder_main(std::stop_token token)
{
	while (!token.stop_requested())
	{
		bool stop = false;
		{
			std::scoped_lock lock(g.mutex);
			stop = g.stop_requested;
		}
		if (stop)
			break;
		if (g.encoder > 0)
		{
			int status = 0;
			pid_t result = waitpid(g.encoder, &status, WNOHANG);
			if (result == g.encoder)
			{
				unlink(RECORD_FILE);
				g.encoder = 0;
				g.recording = false;
				g.stopping = true;
				finalize_recording();
				return;
			}
		}
		std::this_thread::sleep_for(std::chrono::milliseconds(50));
	}

	if (g.encoder > 0)
	{
		// Removing the record file makes Monado close the FIFO, so ffmpeg sees
		// EOF. Opening and closing our own writer also releases a reader that
		// is still blocked in open() when Monado never got a frame.
		int fd = open(FIFO_FILE, O_WRONLY | O_NONBLOCK);
		if (fd >= 0)
			close(fd);
		finalize_recording();
	}
}

bool start_recording()
{
	if (g.recording || g.stopping || g.encoder > 0)
		return false;
	ensure_capture_dir();
	unlink(RECORD_FILE);
	unlink(RECORD_META);
	unlink(STOP_FILE);
	unlink(FIFO_FILE);
	if (mkfifo(FIFO_FILE, 0666) != 0 && errno != EEXIST)
	{
		log_and_publish_error(std::string("recording: fifo: ") + strerror(errno));
		return false;
	}
	chmod(FIFO_FILE, 0666);
	write_text(RECORD_FILE, std::to_string(g.fps) + "\n");

	// Monado writes the readback size when it starts recording; the mirror is
	// 1440x1440 for the PICO 4's square eye.
	std::optional<std::pair<uint32_t, uint32_t>> meta;
	for (int i = 0; i < 200; ++i)
	{
		meta = read_meta(RECORD_META);
		if (meta)
			break;
		std::this_thread::sleep_for(std::chrono::milliseconds(10));
	}
	uint32_t source_width = meta ? meta->first : 1440;
	uint32_t source_height = meta ? meta->second : 1440;
	auto [output_width, output_height] = output_size();

	std::filesystem::path dir = media_directory("Videos");
	g.final_path = unique_path(dir, "FrameShell-" + timestamp(), ".mp4");
	g.temp_path = g.final_path;
	g.temp_path.replace_extension(".part.mp4");
	std::filesystem::remove(g.temp_path);

	if (!spawn_encoder(source_width, source_height, output_width, output_height))
	{
		unlink(RECORD_FILE);
		return false;
	}

	g.started = clock::now();
	g.last_publish = g.started;
	g.started_ns = now_ns();
	g.last_elapsed_ms = 0;
	g.width = output_width;
	g.height = output_height;
	g.stop_requested = false;
	g.recording = true;
	if (g.encoder_thread && g.encoder_thread->joinable())
		g.encoder_thread->join();
	g.encoder_thread.emplace(encoder_main);
	spdlog::info("Capture: recording {}x{} to {}", output_width, output_height, g.final_path.native());
	publish(FRAME_CAPTURE_RECORD_START);
	return true;
}

void stop_recording()
{
	if (!g.recording || g.stopping)
		return;
	g.last_elapsed_ms = uint64_t(std::chrono::duration_cast<std::chrono::milliseconds>(clock::now() - g.started).count());
	g.recording = false;
	g.stopping = true;
	unlink(RECORD_FILE);
	if (g.encoder == 0)
	{
		// The encoder never started (no frame); clean up.
		std::error_code ec;
		std::filesystem::remove(g.temp_path, ec);
		g.temp_path.clear();
		g.final_path.clear();
		g.stopping = false;
		log_and_publish_error("recording had no frames");
		return;
	}
	g.stop_requested = true;
	publish(FRAME_CAPTURE_NONE);
}

void request_screenshot()
{
	ensure_capture_dir();
	unlink(SHOT_RAW);
	unlink(SHOT_META);
	write_text(SCREENSHOT_FILE, "");
	g.screenshot_pending = true;
	g.screenshot_deadline = clock::now() + std::chrono::seconds(5);
}

void screenshot_main(std::stop_token token)
{
	while (!token.stop_requested())
	{
		if (g.screenshot_pending)
		{
			if (std::filesystem::exists(SHOT_META) && std::filesystem::exists(SHOT_RAW))
			{
				auto meta = read_meta(SHOT_META);
				if (meta)
				{
					uint32_t width = meta->first;
					uint32_t height = meta->second;
					std::vector<uint8_t> pixels(size_t(width) * height * 4);
					std::ifstream file(SHOT_RAW, std::ios::binary);
					file.read(reinterpret_cast<char *>(pixels.data()), std::streamsize(pixels.size()));
					if (file)
					{
						// The compositor readback is R8G8B8X8; make the alpha opaque.
						for (size_t i = 3; i < pixels.size(); i += 4)
							pixels[i] = 255;
						std::filesystem::path dir = media_directory("Pictures");
						std::string path = unique_path(dir, "FrameShell-" + timestamp(), ".png");
						if (stbi_write_png(path.c_str(), int(width), int(height), 4, pixels.data(), int(width) * 4))
						{
							g.last_media_path = path;
							spdlog::info("Capture: screenshot {}", path);
							g.screenshot_pending = false;
							publish(FRAME_CAPTURE_SCREENSHOT);
						}
						else
						{
							g.screenshot_pending = false;
							log_and_publish_error("screenshot: cannot write " + path);
						}
					}
				}
				std::error_code ec;
				std::filesystem::remove(SHOT_RAW, ec);
				std::filesystem::remove(SHOT_META, ec);
			}
			else if (clock::now() > g.screenshot_deadline)
			{
				g.screenshot_pending = false;
				log_and_publish_error("screenshot: no frame rendered");
			}
		}
		std::this_thread::sleep_for(std::chrono::milliseconds(20));
	}
}

void handle_command(const std::string & command)
{
	if (command == "screenshot")
	{
		request_screenshot();
		return;
	}
	if (command == "record toggle")
	{
		if (g.recording)
			stop_recording();
		else
			start_recording();
		return;
	}
	if (command == "record start")
	{
		start_recording();
		return;
	}
	if (command == "record stop")
	{
		stop_recording();
		return;
	}
	if (command.starts_with("settings "))
	{
		// The shell sends its capture settings through here; the source is now
		// the compositor image and only duration/scale matter.
		uint32_t width = 0, height = 0, fps = g.fps;
		unsigned long long max_seconds = 0;
		int audio = g.audio ? 1 : 0;
		int parsed = sscanf(
		        command.c_str(), "settings %u %u %llu %d %u", &width, &height, &max_seconds, &audio, &fps);
		if (parsed >= 3)
		{
			g.out_width = width;
			g.out_height = height;
			g.max_seconds = max_seconds;
			if (parsed >= 4)
				g.audio = audio != 0;
			if (parsed >= 5)
				g.fps = fps;
			spdlog::info(
			        "Capture: settings {}x{}, limit {} s, audio {}, {} fps",
			        width,
			        height,
			        max_seconds,
			        g.audio,
			        g.fps);
		}
		return;
	}
	if (command == "status")
	{
		publish(FRAME_CAPTURE_NONE);
		return;
	}
	spdlog::warn("Capture: unknown command '{}'", command);
}

void control_socket_main(std::string path)
{
	int fd = ::socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
	if (fd < 0)
	{
		spdlog::warn("Capture: control socket: {}", strerror(errno));
		return;
	}
	unlink(path.c_str());
	sockaddr_un addr{};
	addr.sun_family = AF_UNIX;
	std::strncpy(addr.sun_path, path.c_str(), sizeof(addr.sun_path) - 1);
	if (::bind(fd, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) != 0)
	{
		spdlog::warn("Capture: bind {}: {}", path, strerror(errno));
		::close(fd);
		return;
	}
	chmod(path.c_str(), 0600);
	{
		std::scoped_lock lock(g.mutex);
		g.control_socket = fd;
	}
	spdlog::info("Capture: control socket {}", path);
	while (g.running)
	{
		char buffer[256];
		ssize_t size = ::recv(fd, buffer, sizeof(buffer) - 1, 0);
		if (size < 0)
		{
			if (errno == EINTR)
				continue;
			break;
		}
		buffer[size] = 0;
		std::string command(buffer);
		while (!command.empty() && (command.back() == '\n' || command.back() == '\r' || command.back() == ' '))
			command.pop_back();
		if (command.empty())
			continue;
		std::scoped_lock lock(g.command_mutex);
		g.commands.push_back(command);
	}
	::close(fd);
	unlink(path.c_str());
	g.control_socket = -1;
}

void init()
{
	ensure_capture_dir();
	g.started = clock::now();
	g.last_publish = g.started;
	g.screenshot_thread = std::jthread(screenshot_main);

	const char * runtime = getenv("XDG_RUNTIME_DIR");
	if (runtime)
	{
		std::string path = std::string(runtime) + "/frame-capture.sock";
		g.control_thread = std::jthread(control_socket_main, path);
	}
}

void shutdown_impl()
{
	if (g.recording)
		stop_recording();
	g.running = false;
	if (g.encoder_thread && g.encoder_thread->joinable())
	{
		g.encoder_thread->request_stop();
		g.encoder_thread->join();
	}
	g.screenshot_thread.request_stop();
	if (g.screenshot_thread.joinable())
		g.screenshot_thread.join();
	if (g.control_socket >= 0)
	{
		::shutdown(g.control_socket, SHUT_RDWR);
		::close(g.control_socket);
	}
	if (g.control_thread.joinable())
		g.control_thread.join();
}
} // namespace

void shutdown()
{
	shutdown_impl();
}

void poll()
{
	static bool initialized = false;
	if (!initialized)
	{
		init();
		initialized = true;
	}

	{
		std::deque<std::string> commands;
		{
			std::scoped_lock lock(g.command_mutex);
			commands.swap(g.commands);
		}
		for (auto & command: commands)
			handle_command(command);
	}

	if (frame_shell::enabled())
	{
		while (auto command = frame_shell::take_command([](const std::string & line) {
			return line.starts_with("capture ");
		}))
		{
			std::string_view line = *command;
			if (line.starts_with("capture "))
				line.remove_prefix(8);
			handle_command(std::string(line));
		}
	}
}

void tick()
{
	if (g.recording)
	{
		if (g.max_seconds)
		{
			auto elapsed = std::chrono::duration_cast<std::chrono::seconds>(clock::now() - g.started).count();
			if (uint64_t(elapsed) >= g.max_seconds)
			{
				spdlog::info("Capture: recording limit reached");
				stop_recording();
			}
		}
		if (g.recording && clock::now() - g.last_publish >= std::chrono::seconds(1))
		{
			g.last_publish = clock::now();
			g.last_elapsed_ms = uint64_t(std::chrono::duration_cast<std::chrono::milliseconds>(clock::now() - g.started).count());
			publish(FRAME_CAPTURE_NONE);
		}
	}
	if (g.screenshot_pending && clock::now() > g.screenshot_deadline)
	{
		g.screenshot_pending = false;
		log_and_publish_error("screenshot: no frame rendered");
	}
}

bool recording()
{
	return g.recording;
}
} // namespace capture

#else
namespace capture
{
void poll() {}
void tick() {}
void shutdown() {}
bool recording() { return false; }
} // namespace capture
#endif
