# The Assistant

A chat panel (Window › Assistant, or the speech bubble at the right of the options bar) that edits
the open document. It runs on OpenAI's models with the person's own API key. Desktop only: the web
build has no panel.

## What it does

- **Do it** edits; **Show me** explains how and changes nothing.
- Edits go on new layers: adjustment and effect layers, masks, text, smart objects. The picture's
  own pixels stay as they are.
- One request is one step in History. **Undo edit** takes it back, **Strength** dials it, **Hold to
  compare** shows the image from before. These last until something else changes the document.
- If the person edits the document during a request, its changes stay separate steps.
- With the SAM 3 model on the computer it selects things by name ("her hair", "the red car"), see
  `docs/select-by-description.md`. That search runs locally. Without the model it selects the
  subject, the sky, colours, tones and shapes.
- **Skin:** evens out blotches and fills blemishes on a layer above the photo. Texture, moles, eyes,
  brows, lips and beards stay. It finds the skin with the SAM 3 model; without it, select the skin first.
- **Light:** lights the subject from one side, warm or cool, and can darken what is around it.
- **Words in a photo:** changes what a sign or label says, in the closest font on the computer, as text
  that stays editable.
- **Attached pictures**, **marks drawn on the image** and **AI Blend into Scene**: see below.
- Recipes: Clean up layers, Portrait polish, Social sizes, Product shot, Mockup.
- A new conversation opens with ideas that fit the document: its selection, layers and text, and what
  the picture looks like (faces, too dark, flat, see-through). This is worked out on the computer.
- **How it works**, in the panel's settings and on its first screen, is a short guide.

## New pictures

OpenAI's image model can add, change, replace or remove what is selected, replace the background,
expand the canvas, redraw the whole image, or make a new cut-out layer. Ask in the chat, or use
**AI Fill** (the sparkles in the panel, or Edit › AI Fill…) without the chat.

- Each result is a layer of its own, masked to what was to change. Nothing outside the mask's soft
  edge changes: the result comes back as a whole picture, and only the masked part is shown.
- Colors are matched to what surrounds the selection, so the join doesn't show as a step in light.
- One picture is made at a time. **Another** makes another variation; the arrows switch between them,
  and the layer keeps them all (12 at most), also in a PSD.
- **Picture quality** is Best (GPT-Image-2.6 Sunburst) or Fast (Flare: quicker, cheaper, smaller).
- Each picture is charged to the person's OpenAI account. The cost shows under the reply. One
  request makes 4 at most. A picture stopped halfway may still be charged.

### Taking something from another picture

The buttons above the message attach picture files or the selected layer, four at most. They go with
the next message and stay usable in that conversation ("picture 1"); AI Fill takes them too. Each is
sent at 1536 pixels at most, without its file name. They aren't saved with the conversation, so after a
restart they have to be attached again.

### Drawing on the image

The pencil draws on the canvas in red, blue or green. Circle something or draw an arrow, then say what
to do there. The marks lie over the image and are no part of the document, its History or its file.

- The model sees them, and can select what is inside a loop or change only what the marks are about.
  A loop opens what it goes around, with some room; a line opens a wider strip along it.
- Escape, Enter, **Done**, another tool or another document end drawing; the marks stay. Delete takes
  the last one back. They go when something came of them, or when the image changes size.
- OpenAI takes either marks or a mask, so here the marks are sent and the result is masked afterwards.

### Blending a layer into the scene

Layer › AI Blend into Scene, or "make it fit in" in the chat, for a picture layer lying over another.
The result is a new layer above it with matching light, color and shadow, limited to the layer and
some room around it. The layer itself stays. The command line and MCP have no such service and say so.

Fine detail and small text in the blended thing can shift, since the model redraws it. A lower
**Strength** brings back more of the original; **Another** tries again.

### Limits

A picture has at most about 2560 × 1440 pixels, so in a large photo a large generated area
is softer than the photo around it. Redrawing the whole image can shift faces and fine detail. A
canvas longer than about 3:1 can't be sent whole. Some OpenAI accounts must verify their
organization before they may use the image model; the panel then shows OpenAI's message.

## Skin, light and words in a photo

Three engine commands (`crates/engine-core/src/cmd/portrait_cmds.rs`) that also work without the
Assistant, through the CLI and MCP. Each reads the picture as it looks up to the active layer and
changes no other layer.

- `layer.newSkinCleanUp` works by size of detail (`algo::skin`): finer than a pore stays, blotches go
  toward an edge-keeping average, compact dark or red spots are filled from the skin around them. The
  sizes follow each face's width.
- `layer.newLightLayer` guesses the shape of things (`algo::lamp`): the subject's outline is taken as
  round and a face as an ellipsoid with a nose. It makes a group: Light in Soft Light over Shade in
  Multiply.
- `select.letters` selects the letters in a box (`algo::segment::letters`). With `text`, what they
  say, it also finds the font (`text::match_words`): faces whose own setting of those words has about
  the right shape are drawn and laid over the letters.

Limits: the light casts no shadows and can't remove strong ones that are there. Words must lie flat,
face the camera and be on a fairly plain surface. New words are sharp, so in a blurred photo they can
look added.

## Preferences and looks

Both are kept in `assistant/kept.json` in the app's settings folder (`crates/assistant/src/kept.rs`).

- **What it remembers** (the gear): short sentences such as "Keep my edits subtle", sent with every
  message. Say "remember…" and the assistant asks before it saves one; or add, change and delete
  them there.
- **Your looks** (the magic wand): save the image's look under a name and use it on another image with
  one click, or ask for it in the chat. From the panel this runs on the computer: no key, no cost.

A look is the visible adjustment and effect layers that cover the whole image, with their settings,
opacity and blend mode. Left out, with the reason: layers with a painted mask, layers clipped to another,
effects inside groups, and color tables loaded from a file. Sizes in an effect, such as a blur's
radius, stay in pixels, so on a much larger image they look smaller.

If the file can't be read, the panel says so and leaves it alone; nothing new is saved until it is
repaired or moved away.

## What it may not do

`crates/assistant/src/policy.rs` holds both lists.

- **Never:** open, save, export, print or delete files, change preferences, plug-ins or recorded
  actions, or touch another open document.
- **Asks first (Allow / Deny):** merging or flattening, rasterizing, deleting a layer or channel it
  didn't make, resizing the whole image, changing the color mode.

- **Asks every time:** remembering something for later conversations.
- **Asks once:** making pictures, since it sends more of the image and costs more.

The worker checks the list before each step, and `assistant::gate` (ui-egui) checks it again in
front of the engine, also for commands that run inside other commands.

## What leaves the computer

The message, the preferences, the looks' names and the names of their layers, the document's size,
layer names and text, and JPEG previews of at most 1024 pixels go
to OpenAI. The panel asks before the first message. Making a picture also sends the area around the selection
(or the whole image) as a PNG of at most about 2560 × 1440 pixels; layers above it are left out, and
where something is replaced or removed, what was there is hidden first. Attached pictures and what is
drawn are sent with the message they belong to, and with the pictures made from it. Chat requests and picture
edits are sent with `store: false`. The file itself is never sent.

The key is kept in the macOS Keychain, or read from `OPENAI_API_KEY` (the only way on Windows and
Linux). Conversations are saved without their pictures in the app's settings folder.

## How a request runs

- `crates/assistant` (no workspace dependencies) has the conversation loop, the OpenAI client, the
  tools, the permission list and the prompt. It reaches the app through the `Host` and `Hooks` traits.
- `crates/ui-egui/src/assistant.rs` runs a request on a worker thread. Its commands come back to
  the UI thread as control requests and run through `control::handle`, as automation's do.
- A picture: `toolbox/pictures.rs` words the request and picks the layer, `assistant/scene.rs`
  (ui-egui) and `generative_cmds::pixels` (engine-core) ready the area, the mask and the match, and
  `painter.rs` asks the image API. `layer.generative.place` lays the result down. The colour
  matching and the hidden placeholder are adapted from texjer's work in
  [PR 10903](https://github.com/storytold/photocraft/pull/10903).
- `Session::mark_history` and `fold_history` (engine-core) make the steps one.
- A request stops after 8 calls to the model.

## Trying it without OpenAI

`PHOTOCRAFT_ASSISTANT_ENDPOINT` sends requests to another address (https, or http on this computer).
The tests in `crates/ui-egui/src/assistant/tests.rs` run a scripted model that way, with the real
engine behind it.
