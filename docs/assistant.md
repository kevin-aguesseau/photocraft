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
- Recipes: Clean up layers, Portrait polish, Social sizes, Product shot, Mockup.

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

Limits: a picture has at most about 2560 × 1440 pixels, so in a large photo a large generated area
is softer than the photo around it. Redrawing the whole image can shift faces and fine detail. A
canvas longer than about 3:1 can't be sent whole. Some OpenAI accounts must verify their
organization before they may use the image model; the panel then shows OpenAI's message.

## What it may not do

`crates/assistant/src/policy.rs` holds both lists.

- **Never:** open, save, export, print or delete files, change preferences, plug-ins or recorded
  actions, or touch another open document.
- **Asks first (Allow / Deny):** merging or flattening, rasterizing, deleting a layer or channel it
  didn't make, resizing the whole image, changing the color mode.

- **Asks once:** making pictures, since it sends more of the image and costs more.

The worker checks the list before each step, and `assistant::gate` (ui-egui) checks it again in
front of the engine, also for commands that run inside other commands.

## What leaves the computer

The message, the document's size, layer names and text, and JPEG previews of at most 1024 pixels go
to OpenAI. The panel asks before the first message. Making a picture also sends the area around the selection
(or the whole image) as a PNG of at most about 2560 × 1440 pixels; layers above it are left out, and
where something is replaced or removed, what was there is hidden first. Chat requests and picture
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
