# Motion of a picture

`agentengine run "step 2; shot --overlay motion --size 640x360; call drawn at=[320,180]"`
shows the movement of each visible point since the tick before, with the shutter
open or closed. This includes motion of the eye. A player window follows the
last picture actually presented in that view.

Orange moves right, blue left, green down, violet up. More colour means a
longer move. White mixed in marks an unreliable earlier point. Look for it on
a newly uncovered wall and through glass. A fresh view, a change of camera or
subject, a cut or a jump starts with zero motion and full rejection. A custom
eye with no matching camera does too.

`call drawn` includes `motion` for a picture that asked for it. Its `size` is the
scene resolution before enlargement. `index` counts from zero after a reset.
`jitter` is the projection shift in pixels. `exposure` is a linear multiplier.
`draws` counts repeated surface draws. `gpu_ms` is the latest measured time
on the card for all motion passes, or null without timestamps.

`call drawn at=[x,y]` also gives `motion.pixel`. Count render pixels from zero at
the top left. Subtract `pixels` from `at` to get the earlier place. The shift of
the projection is already removed. `reactive` goes from zero for a match to one
when the previous colour should be ignored. `depth` runs from one at the near
plane to zero at the far plane. `color` is linear scene colour before the lens.
This single pixel read waits for the graphics card.

An independent shot has no previous depth for finding a newly visible patch.
A moving figure follows its rigid pose and rejects at least half of the
previous colour until the earlier bent surface is available.
