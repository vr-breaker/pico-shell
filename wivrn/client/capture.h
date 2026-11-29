#pragma once

// Screenshot/recording control for the shell. Monado captures the final
// composited left eye; this process drives the hardware encoder (FIFO) and
// writes PNGs, then reports the state to the shell.
namespace capture
{
void poll();
void tick();
void shutdown();
bool recording();
}
