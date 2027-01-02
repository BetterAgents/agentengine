# Notes from the one who plays

Somebody plays your game and something is wrong. They press F7, point at it and write "too fast here". You get that
moment: their words, what they point at, the state, the last seconds and a picture.

## For an agent

```sh
agentengine run --window        # for the player. Say what you would like to know
agentengine notes --wait        # until they have said something
3  "too fast", at wolf, 4 s ago  new
go there: agentengine notes 3
```

Nobody has to wait: while a note is unread, every other command ends with a line about it. `notes` lists what is open.

`agentengine notes 3` tells what is known, and then starts a game without a window at that moment. The window of the
player goes on.

```text
note 3 from the player, 12 s ago: "too fast"
points at wolf
  beast {bite: 4, speed: 9}  assets/prefabs/wolf.toml:6
  transform {position: [31.2, 0, 4.5]}  from the code
they play hero
  legs {speed: 5}  assets/scenes/wood.toml:12
  and animator, character, model: note.json has them
the game counts {hearts: 2, score: 40}
scene wood, tick 5204, seed 1
keys, by seconds before it: -3.40 jump (space) down; -3.31 space up; -0.62 f (no action) down
told 1.4 s before it: the wolf has seen you
.x/notes/3/picture.png  (the ring is where they point)
.x/notes/3/hands.txt  (all keys and sticks)
a game stands at that moment, tick 5204 (process 812, without a window, held); the window of the player goes on ..
```

The ring shows what they mean, so look at the picture first. A word like "here" can also mean the place, or what they
have just done. Then repair it, and say so:

```sh
agentengine notes 3 --done "speed of the wolf 9 to 6"
```

The game of the next note takes the place of this one, and `--done` ends it. `--beside` keeps several. Each client of
`agentengine mcp` has its own, and all calls from a shell share one. What such a game saves is gone with it, so the
saved games of the player stay as they are.

## After the repair

```sh
agentengine notes 3 --again                                  # the seconds before it: the same input, in the game of now
agentengine notes 3 --done "speed of the wolf 9 to 6"        # builds first if the player has a window
agentengine notes --wait
3  "too fast", at wolf, 2 min ago  done: speed of the wolf 9 to 6  better, says the player
```

A kept state has the values of its time, also those that you have repaired since. So a note keeps what a new game began
with too. Where a new game begins with something else now, and play had not changed it there, `notes 3` takes the new
value. It names each, and what it could not take: a thing that is new in a scene comes only with a new game, and one that
is gone stays.

`--done` offers the player that moment in their window. Their own game waits while they try it, and nothing of the trial
gets into it or its saves. If it is still wrong, what they say then is a new note that names the old one. As long as they
try it, commands such as `state`, `step` and `look` to that window are refused, because they would mean the trial. Nobody
can begin to try while you record or hold that game.

What somebody has told you in a chat can be a note too: `agentengine notes add "too fast" --at 640,360`.

If the code has changed so much that the old state no longer fits, `notes 3` says why. The words, the picture and
`hands.txt` need no game.

## For the person

| | |
| --- | --- |
| F7, or Select and Start on a gamepad | The game stands still, and the card opens |
| A click, or left stick and right trigger | That is what you mean. Without one it is where the pointer was |
| The words below the field | For a gamepad, or to be quick. They go into the text |
| Enter, or Start | Keep it. F7 does that too |
| Escape, or B | Drop it. With words on the card it asks once more |

When something is repaired, the window says so. F7 then has a button "Try it", which goes some seconds before the note
and waits for your first key. F7 again asks whether it is better. "Once more" begins anew and "My game" goes back to
yours without an answer. "Another" shows the next one, if several are repaired. F1 is closed meanwhile, because it
writes into the files of your own game. If the program itself has changed, the button starts the new one first, and your
game goes on in it from the same place. If the old moment does not load any more, play on and say on the same card how
it is now.

Any keyboard and any language can write, with its dead keys and input methods. If the program ends while you write, the
words are kept. In an online room the game goes on behind the card, and the note has the moment in which it was opened,
with the keys but without a recording.

## For the game

`settings.note_key = "f6".into()` takes another key, and `""` none. A game that uses the key itself keeps it. Builds
for players have none of this.

Notes lie in `.x/notes`, one folder for each, and belong in no repository. `note.json` has all that is known as data.
