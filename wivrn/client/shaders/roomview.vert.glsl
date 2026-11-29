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

layout(location = 0) out vec2 v_ndc;

out gl_PerVertex
{
    vec4 gl_Position;
};

void main()
{
    // A single triangle that covers the whole viewport.
    vec2 position = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    v_ndc = position * 2.0 - 1.0;
    gl_Position = vec4(v_ndc, 0.0, 1.0);
}
