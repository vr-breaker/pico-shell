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

#version 450

#extension GL_EXT_multiview : require

layout(push_constant) uniform push_constants
{
    // (tan(angleLeft), tan(angleRight), tan(angleUp), tan(angleDown)) per view
    vec4 tan_view[2];
    // fx / width, fy / height, cx / width, cy / height
    vec4 intrinsics;
    // Kannala-Brandt k1..k4
    vec4 distortion;
    // 1 / width, 1 / height, unused, unused
    vec4 inv_size;
    // Rotation from the head (OpenXR view axes) to the camera (OpenVR camera axes)
    mat3x4 camera_from_head;
} pc;

// The two planes of the NV12 image, split so that the chroma can be filtered properly.
layout(set = 0, binding = 3) uniform sampler2D roomview_luma;
layout(set = 0, binding = 4) uniform sampler2D roomview_chroma;

layout(location = 0) in vec2 v_ndc;
layout(location = 0) out vec4 out_color;

vec3 srgb_to_linear(vec3 colour)
{
    vec3 low = colour / 12.92;
    vec3 high = pow((colour + 0.055) / 1.055, vec3(2.4));
    return mix(low, high, greaterThan(colour, vec3(0.04045)));
}

void main()
{
    vec4 tan_angles = pc.tan_view[gl_ViewIndex];

    // View direction from the pixel, in the OpenXR view axes (x right, y up, z back).
    float x = v_ndc.x * (tan_angles.y - tan_angles.x) * 0.5 + (tan_angles.x + tan_angles.y) * 0.5;
    float y = v_ndc.y * (tan_angles.w - tan_angles.z) * 0.5 + (tan_angles.z + tan_angles.w) * 0.5;
    vec3 direction = normalize(vec3(x, y, -1.0));

    // The camera's OpenVR axes are x right, y up, z back, like the view axes.
    vec3 camera = (pc.camera_from_head * direction).xyz;

    // The camera model is in computer-vision axes: x right, y down, z forward.
    vec3 cv = vec3(camera.x, -camera.y, -camera.z);

    float radius = length(cv.xy);
    float theta = atan(radius, cv.z);
    float theta2 = theta * theta;
    float theta_distorted = theta *
                            (1.0 +
                             pc.distortion.x * theta2 +
                             pc.distortion.y * theta2 * theta2 +
                             pc.distortion.z * theta2 * theta2 * theta2 +
                             pc.distortion.w * theta2 * theta2 * theta2 * theta2);

    vec2 distorted = radius > 1e-6 ? cv.xy / radius * theta_distorted : vec2(0.0);
    vec2 uv = vec2(pc.intrinsics.x * distorted.x + pc.intrinsics.z,
                   pc.intrinsics.y * distorted.y + pc.intrinsics.w);

    // The camera only covers its own field of view; fade to transparent at the image edges.
    vec2 edge = min(uv, 1.0 - uv);
    float fade = smoothstep(0.0, 0.015, min(edge.x, edge.y));
    if (fade <= 0.0)
    {
        out_color = vec4(0.0);
        return;
    }

    vec2 pixel = uv / pc.inv_size.xy;

    // Luma at the image's full resolution.
    vec2 luma_uv = (pixel + 0.5) * pc.inv_size.xy;
    float luma = texture(roomview_luma, luma_uv).r;

    // Chroma: one Cb, Cr sample per 2x2 block, at half the image's resolution.
    vec2 chroma = clamp((pixel - 0.5) * 0.5,
                        vec2(0.0),
                        vec2(0.5 / pc.inv_size.x - 1.0, 0.5 / pc.inv_size.y - 1.0));
    vec2 chroma_uv = vec2((2.0 * chroma.x + 1.0) * pc.inv_size.x,
                          (2.0 * chroma.y + 1.0) * pc.inv_size.y);
    vec2 chroma_sample = texture(roomview_chroma, chroma_uv).rg;
    float cb = chroma_sample.x;
    float cr = chroma_sample.y;

    // Full-range BT.601, matching the producer's NV12 conversion.
    vec3 rgb = vec3(luma + 1.402 * (cr - 0.5),
                    luma - 0.344136 * (cb - 0.5) - 0.714136 * (cr - 0.5),
                    luma + 1.772 * (cb - 0.5));

    // The swapchain is sRGB; the camera's values are already sRGB-encoded.
    out_color = vec4(srgb_to_linear(clamp(rgb, 0.0, 1.0)) * fade, fade);
}
