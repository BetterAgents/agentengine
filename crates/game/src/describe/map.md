# Stream scenes around players

In `assets/maps/fields.toml` write

```toml
cell = 256
near = 384
ahead = 45
always = ["base"]
cells = "fields/*"

[places.loft]
scene = "loft"
doors = ["ladder"]

[budget]
entities = 512
colliders = 256
tiles = 32
```

Keep the player in `assets/scenes/base.toml` with `anchor = {}`. Each anchor
requests nearby squares and places. A place uses its nearest named door.
Put the marker at the entrance. The file supplies its position while away.
Use world coordinates. The file `assets/scenes/fields/3_-2.toml` covers
X from 768 to 1024 and Z from -512 to -256. The lower edges belong to it.

Use `start.map("fields")?`, store the Map in the game and implement
`Game::map` and `Game::map_mut`. The engine advances it before the game step.
`Step::cells()` reports completed moves. `Step::cell_batches()` gives each
tick's work. A cell has at least `ahead` ticks to prepare and the budget
is shared across the whole map. Cells stay another 64 metres beyond
`near`. Balance each `map.hold(cell)` with `map.release(&cell)`.

`agentengine call map` lists live, scheduled and retained cells. Pass
`{"all":true}` for every file or `{"cell":"place:loft"}` to inspect one.
`why` describes demand at the current anchor positions. A booked move
still finishes. `next` and `scheduled` give the next batch and completion
ticks. `work` and `installed` count entities, colliders and walking tiles.
The scene marker counts as an entity. `present` includes retained objects.

`picture` reports bytes from the last draw and each level's share of 16
pixels. Count a shared block once. `picture_bytes` gives the total. Before
the first draw these numbers are unavailable. `recent_waits` comes from
the session log. Compare time blocked (`wait_ms`) and cell data preparation
(`prepare_ms`) with ticks available since the last request (`lead_ticks`).
Inspection does not advance the clock or request a cell.

After a shot, `agentengine call drawn` gives the last picture's `stream`.
Of `list_total` draw lists, `lists` were rebuilt in `list_ms` milliseconds
on the CPU. Each view counts its own cells and a list for any objects
outside cells. `reused` counts retained objects including their passes.
`rows` counts direct instance rows written for the views. Shared resources
count once in `total.uploaded`, in bytes.

Use `agentengine shot --view map` to see all squares from above, including
unloaded ones. X increases to the right and Z down the picture. Add
`--overlay cells3` to any other view for the same marks. Mint means live,
slate away, gold arriving and red leaving. A violet inset marks a hold.
The ticks after `in` and `out` give completion times. Cyan circles locate
anchors and white squares show entrances, including ones in unloaded cells.

`agentengine critic --route` checks waits, stale scenery, coverage and
memory on return. Repeat a fixed camera and picture size after leaving
and returning to the same live cells to compare memory. Include two
adjacent ticks with the same view and lighting to check for a jump at a
transition. In `Game::playtest` give the bot a player
and call `bot.plan(Bot::visit_cells)` to walk to random squares and back.
