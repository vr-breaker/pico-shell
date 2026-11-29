/*
 * WiVRn VR streaming
 * Copyright (C) 2024  Guillaume Meunier <guillaume.meunier@centraliens.net>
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

#include "scene.h"
#include <cstdint>
#include <entt/fwd.hpp>
#include <filesystem>
#include <memory>
#include <vector>
#include <optional>
#include <glm/glm.hpp>
#include <magic_enum_containers.hpp>
#include <span>
#include <xr/space.h>
#include <openxr/openxr.h>

namespace renderer
{
struct material;
}

/// The battery strip on the bottom of a controller model.
struct controller_battery_bar
{
	entt::entity root = entt::null;
	// The fill is split into small curved slivers; the first N/level of them show.
	std::vector<entt::entity> segments;
	std::shared_ptr<renderer::material> fill_material;
	int shown_level = -2;
};

struct input_profile
{
	std::string id;

	entt::entity left_ray;
	entt::entity right_ray;

	controller_battery_bar left_battery_bar;
	controller_battery_bar right_battery_bar;


	magic_enum::containers::array<xr::spaces, std::pair<glm::vec3, glm::quat>> offset;

	input_profile(scene & scene, const std::filesystem::path & json_profile, uint32_t layer_mask_controller, uint32_t layer_mask_ray, XrAction left_trigger = XR_NULL_HANDLE, XrAction right_trigger = XR_NULL_HANDLE);

	// application::poll_actions() must have been called before
	void apply(
	        entt::registry & scene,
	        XrSpace world_space,
	        XrTime predicted_display_time,
	        bool hide_left_controller,
	        bool hide_left_ray,
	        bool hide_right_controller,
	        bool hide_right_ray,
	        std::span<glm::mat4> world_to_window);
};
