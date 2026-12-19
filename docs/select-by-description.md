# Select by description

Select › By Description… (`select.byDescription`) selects what a few English words name: "the red
car", "her hair", "the tree on the right". It runs on this computer and uploads nothing.

## The model

It needs SAM 3 (`facebook/sam3`, about 3.4 GB), under Meta's SAM License. PhotoCraft includes no copy
and downloads none. It looks in:

1. the folder `PHOTOCRAFT_SAM3_DIR` names, and then nowhere else;
2. `models/sam3` in PhotoCraft's settings folder;
3. `models/sam3` in LightCraft's settings folder, where LightCraft's own download goes.

Without the model the menu item is unavailable, and everything else works as it did before. With
it, these also use it, and fall back to their own method if it fails:

- Select › Subject: a person or animal first, then a building, vehicle, plant or food;
- Select › Sky, unless `threshold` or `softness` is given;
- Remove Background.

A search takes about 5 to 13 seconds on an Apple M-series graphics chip, up to 20 the first time. The model studies the
picture, then looks again up close at what it found, for a better edge. The picture's study is kept,
so the next phrase on it is quicker. A progress bar with Cancel shows meanwhile. The model is
dropped from memory after 10 minutes without use. The web build has no model.

## What it understands

- **A thing**, in one to four words: "window", "red car", "person in a blue coat".
- **A place or size**, when there are several: left, right, top, bottom, middle, biggest, smallest.
- **Whose**: "her hair", "the man's hat". The thing is kept where it lies on that person.

Scripts can give the place separately: `{"name": "tree", "at": "right"}`. `mode` joins it to the
selection there is. The result lists every match with its bounds and how sure the model is. If
nothing matches, the selection stays as it was.

## In the code

- `crates/segment`: the `Finder` trait and the model (feature `sam3`).
- `photocraft_engine::named_cmds`: the words, the choice and the command.
- `photocraft_algo::segment::named`: the model answers on a 288 × 288 grid; this fits the edge to
  the picture's own pixels.
- `photocraft_automation::named`: where the model's files are.
