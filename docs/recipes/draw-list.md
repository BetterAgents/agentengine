# Why does a picture take longer when another map cell comes into view?

<!-- words: draw lists, map streaming, cell uploads, spike, frame time, cells3 -->

In a running game with a map, take a picture just before crossing a cell
boundary. Read the counts before taking another picture.

```sh
agentengine shot --overlay cells3
agentengine call drawn
agentengine call map
```

Repeat just across the boundary, then once more without stepping. Mint
squares are live, gold ones are arriving, and red ones are leaving.
`call map` gives the tick of each move. A camera can also switch to a
more detailed cell before the player crosses the line.

Look in `stream` from `call drawn`. If `lists` is 1 and `list_total` is
41, the renderer rebuilt one list and kept forty. Each camera has its
own lists, including one for objects outside cells if there are any.
`list_ms` measures the CPU time to put them together. `rows` counts
direct instance rows written for the views. An unchanged picture should
need no new lists or rows once `pending` reaches zero.

If `total.uploaded` is large, check `kinds` for meshes, copies and
textures. This is a count of shared bytes. Two cameras can draw the same
copies with separate rows and pay for their upload just once. If many
lists change with a stationary camera, look for scenery that the game
removes and adds again every tick. Move its parent instead.

Set `AGENTENGINE_LISTS=1` when starting the game to see why the renderer
rebuilt each draw list. Look in stderr for the node and the check that failed.

See [slow-frame](slow-frame.md) to separate drawing time from the step.
