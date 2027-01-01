# Pixel motion

`shot --overlay motion` shows where a visible point went since the previous tick.
Orange moves right, blue left, green down and violet up. Longer moves have stronger
colour. White mixed into a pixel means that less of the earlier picture can be
trusted. For example, a grey strip behind a moving box is newly visible wall.
A first picture with no earlier tick is still and rejects all history.

For a renderer, set `view.environment.vectors = Some(Default::default())` before
loading. Set `MotionVectors::overlay` to see the field. Prepare any particles with
`Particles::for_environment` for that view too. Motion can be requested with the
shutter closed. An ordinary view pays for neither the textures nor the pipelines.

## Which picture came before

Use a separate target for each independent view. After recording the view, take
its token with `Renderer::recorded_motion` before drawing another view. Call
`MotionFrame::presented` on it only after the recording was submitted and the
picture actually presented. Drop it on failure or a skipped frame. A screenshot,
a failed submission and an abandoned encoder cannot advance window history.

Give the camera and its subject stable identities. Set `cut` on a switch, a load
or a gap in presentation. A new view, a changed identity, reversed time and a
jump of the eye also clear history. Use `owners` when the copies of a mesh can
change hands, and `cuts` for individual discontinuities. An isolated picture can
instead supply a `MotionSample` with the earlier eye, time in seconds and world
poses by node and copy number. An omitted pose stays at its current place.
Mark new copies as cuts. This mode has no earlier depth picture for testing
visibility.

## Reading a pixel

After submission, `Renderer::motion_report` gives the render size, sample index,
shift of the geometry in pixels, exposure multiplier, reset flag and number of
repeated surface draws. `Renderer::motion_pixel` waits for the card and returns
one pixel counted from the top left. A positive X moves right, a positive Y down.
Subtract this vector from the pixel to find the earlier place. The vector excludes
the projection shift. Depth runs from one at the near plane to zero at the far
plane. Colour is linear, before the lens. The reactive value runs from zero for
a match to one for a missing or unreliable sample. A stationary or solid point is
rejected where everything within a pixel of its earlier place was nearer to the eye.
One pixel is not enough, since a shift lets a thin rail fall between two of them.
What a pane or a particle covered and has left is rejected as well. Upscaling also
gets a second mask with nothing but the opacity of what blends in.

The renderer projects stationary points from depth. It repeats the vertex shader
of each moving surface with the earlier frame and instances, including wind,
waves and custom vertex helpers. The nearest covered sample supplies depth and
motion. Particles, glows and glass that hides half or more bring their own motion and
reject history according to opacity. Clearer glass with `blend=mix` keeps the motion
behind it, with half the rejection. Where it came or went, all is rejected. Refracting water
and figures with bones reject at least half.

A figure is drawn from the vertices of its earlier pose, so its limbs have their
own motion. Set that pose with `Figure::previous_pose`. Without one it bends as it
does now and only its place moves.

The `fn vertex` of a surface function is asked with the earlier time, but with the numbers
of now. What moves only because a number changes has no motion here.

What only colours the picture below it leaves the motion there alone and adds to
the rejection. This is a surface with `depth=none`, or one that reads the scene as
`decal.wgsl` does: blended, `cull=front` and `depth=read`.
