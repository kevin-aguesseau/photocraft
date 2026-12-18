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
- Recipes: Clean up layers, Portrait polish, Social sizes.

## What it may not do

`crates/assistant/src/policy.rs` holds both lists.

- **Never:** open, save, export, print or delete files, change preferences, plug-ins or recorded
  actions, or touch another open document.
- **Asks first (Allow / Deny):** merging or flattening, rasterizing, deleting a layer or channel it
  didn't make, resizing the whole image, changing the color mode.

The worker checks the list before each step, and `assistant::gate` (ui-egui) checks it again in
front of the engine, also for commands that run inside other commands.

## What leaves the computer

The message, the document's size, layer names and text, and JPEG previews of at most 1024 pixels go
to OpenAI. The panel asks before the first message. Requests are sent with `store: false`. The file
itself is never sent.

The key is kept in the macOS Keychain, or read from `OPENAI_API_KEY` (the only way on Windows and
Linux). Conversations are saved without their pictures in the app's settings folder.

## How a request runs

- `crates/assistant` (no workspace dependencies) has the conversation loop, the OpenAI client, the
  tools, the permission list and the prompt. It reaches the app through the `Host` and `Hooks` traits.
- `crates/ui-egui/src/assistant.rs` runs a request on a worker thread. Its commands come back to
  the UI thread as control requests and run through `control::handle`, as automation's do.
- `Session::mark_history` and `fold_history` (engine-core) make the steps one.
- A request stops after 8 calls to the model.

## Trying it without OpenAI

`PHOTOCRAFT_ASSISTANT_ENDPOINT` sends requests to another address (https, or http on this computer).
The tests in `crates/ui-egui/src/assistant/tests.rs` run a scripted model that way, with the real
engine behind it.
