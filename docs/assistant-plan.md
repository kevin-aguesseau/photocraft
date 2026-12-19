# PhotoCraft Assistant: how it works and build plan

*Fork-local feature on `kevin/ai-assistant`. Status: plan, nothing built yet (18 December 2026).*

## What it is

A chat panel docked beside the image. You describe what you want; it looks at your document, makes the
edit with PhotoCraft's own commands, checks the result and tells you what it did. When an edit needs
new pixels (add, replace, extend, new background), it uses an image model and puts the result on its
own layer.

The rule that shapes everything: **your original pixels are never overwritten.** Every edit arrives
as a layer, a mask or an adjustment you can open, change, hide or delete by hand.

## How one request works

Example: *"Replace the sky with a stormy one and make the house warmer."*

1. **Look.** PhotoCraft sends the message, the layer list, the current selection and a 1024 px preview.
2. **Plan.** The chat model picks tools. Here: select the sky, generate, select the house, adjust.
3. **Select.** It makes a selection and looks at it as a red overlay before relying on it.
4. **Edit.** A generated sky on its own masked layer; a masked Photo Filter layer for the house.
5. **Check.** It looks at the result and corrects it, at most 3 times.
6. **Report.** One or two plain sentences, the layers it made, the cost, and 2-3 suggested next steps.

The whole request is **one undo step**. Stop ends it at any time and keeps what is already done.

## What it can do

| Area | Examples | How | Phase |
|---|---|---|---|
| Colour and light | "warmer", "more contrast", "moody" | Adjustment layers (17 kinds) | 1 |
| Local edits | "brighten the person", "darken the sky" | Selection, then a masked adjustment layer | 1, better in 3 |
| Remove things | "remove the bin on the left" | Remove tool or Content-Aware Fill, on a new layer | 1, better in 2 |
| Layers | "name and group these", "put the logo top right" | Layer, transform and align commands | 1 |
| Text and style | "add a title in white", "add a soft shadow" | Type layers, layer styles | 1 |
| Filters | "blur the background", "add grain" | Smart filters where possible | 1 |
| Size and shape | "crop to 4:5", "make it 1080 px wide" | Crop, Image Size, Canvas Size | 1 |
| Advice | "what would you improve?" | Looks and suggests, changes nothing | 1 |
| Teach me | "show me how you'd do it" | Explains the steps in PhotoCraft's own tools, changes nothing | 1 |
| Fine-tune | "a bit less" | A strength slider and before/after on the layers it just made | 1 |
| Ready-made jobs | "clean up my layers", "make social sizes" | Short recipes run through the normal tools | 1, more in 2 |
| AI Fill | "add a boat here", "change the jacket to red leather" | Image model, masked generative layer with variations | 2 |
| AI Expand | "extend this to 16:9" | Larger canvas, then fill the new area | 2 |
| New background or image | "put this on a marble table" | Subject mask plus a generated layer | 2 |
| Whole-image change | "make it autumn", "turn day into dusk" | Image model, result on its own layer | 2 |
| Follow a picture | "use this fabric on the sofa" | A reference picture sent with the request | 2 |
| Blend into the scene | "make the cut-out person look like they belong" | Matches light and colour, adds a shadow | 2 |
| Draw to direct | Circle the vase: "make this blue" | Your marks are sent as a guide, never printed | 2 |
| Pick things by name | "the tree on the right", "her hair" | SAM 3, running on this Mac | 3 |

Anything else in PhotoCraft's 1,109 commands stays reachable: the assistant can search for a command
and read its options before running it.

### What it asks about first

An Allow / Deny card appears before flattening or merging, rasterizing, deleting a layer it didn't
make, resizing the whole image, or changing colour mode.

### What it never does

- Open, save, export or delete files. The assistant has a permission list of its own, checked before
  every step and again in front of the editor.
- Change preferences, plug-ins or recorded Actions (blocked by the assistant's own permission list).
- Edit other open documents.

### Honest limits

- Generated areas are made at the image model's size and scaled to fit, so a large fill in a
  high-resolution photo will look softer than the photo around it.
- OpenAI's mask is guidance, not a hard edge. PhotoCraft applies its own mask, so nothing outside it
  changes, but the join may need a retry.
- Before phase 3, "select the person" uses PhotoCraft's built-in method, which its own docs call a
  colour and smoothness heuristic for sky, and which struggles with hair and busy backgrounds.

## What we bring over from Adobe Firefly

From Adobe's public announcements and help pages, checked on 18 December 2026. We take ideas only:
the project's rules forbid copying another product's wording, artwork or feature names, so ours are
called AI Fill, AI Expand and so on.

| What Adobe offers | Ours | Phase |
|---|---|---|
| Chat assistant that runs multi-step edits, shows its steps and asks questions | Core of the assistant. For bigger jobs it shows a short plan first and waits for your OK | 1 |
| Choice of doing the edit or guiding you through it | A Do it / Show me switch | 1 |
| Ready-made workflows started from one prompt | Recipes: clean up layers, portrait polish, social sizes; product shots and mockups need phase 2 | 1-2 |
| Sliders to dial an AI edit up or down | Normal edits: a strength slider, instant and free because they are layers. Generated edits: fade the layer | 1-2 |
| Quick before and after | Hold to compare, for the last request | 1 |
| Generative fill, remove, expand, background | AI Fill, Remove, AI Expand, AI Background | 2 |
| Prompt to edit the whole image, no selection | Same, on its own layer | 2 |
| Drawing on the image to direct an edit | Same. GPT-Image-2.6 accepts marks on a separate layer directly | 2 |
| Reference pictures | Same: attach to the chat or pick a layer | 2 |
| Blending a placed object into a scene | Same, also from the menu: Layer › AI Blend into Scene | 2 |
| Editing one object and leaving the rest | Comes from selecting by name | 3 |
| Remembering your preferences | A list you can read, edit and clear; it only saves what you agree to | 4 |
| Changing text inside a photo | Match Font exists here; remove the old text, add a real type layer | 4 |
| Skin clean-up, relighting | Retouch on a separate layer; better use of the existing Relight filter | 4 |

**Left out:** video, audio, storyboards, stock library, cloud sharing and review, training custom
models, and bulk production. They belong to a cloud suite, not an image editor on your Mac.
**Not yet:** AI upscaling, because it needs a specialist model. The image model we chose redraws
detail instead of recovering it.

Sources: Adobe on the [assistant](https://blog.adobe.com/en/publish/2026/04/27/firefly-ai-assistant-public-beta),
[guided editing](https://blog.adobe.com/en/publish/2026/03/10/image-editing-just-got-smarter-with-ai-photoshop-firefly),
[sliders and markup](https://blog.adobe.com/en/publish/2026/04/09/new-image-editing-features-adobe-firefly-get-you-from-almost-there-to-exactly-right),
[Photoshop in August](https://blog.adobe.com/en/publish/2026/08/27/new-photoshop-innovations-bring-you-more-choice-control-at-every-stage-of-your-creative-process),
[Photoshop in November](https://news.adobe.com/news/2026/11/adobe-transforms-creative-cloud-tools) and
[Firefly in November](https://community.adobe.com/announcements-402/new-in-firefly-from-adobe-max-2026-relight-skin-cleanup-edit-text-more-1653138).
Adobe's help site blocks automated reading, so its pages were only seen through search summaries.

## What carries over from LightCraft, and what changes

| Part | LightCraft | PhotoCraft |
|---|---|---|
| Chat engine, streaming, Stop, cost, history, suggestion pills | Built | Port, same behaviour |
| Edits | Develop sliders on one photo | Layers, masks, selections, text, filters |
| What the model sees | Photo and develop settings | Layer tree, selection, canvas, active layer |
| New pixels | Not possible (parked) | Phase 2 |
| Smart selection | SAM 3, built in | Phase 3, reusing the model already on this Mac |
| Permission | Risky words in a command's name | An explicit list: allowed, ask, never |
| Undo | `merge_undo` | PhotoCraft's Actions feature already folds steps into one; needs a small public entry point |
| Conversations | Saved with the library | Saved per document path in PhotoCraft's settings folder |
| Result chips | "Exposure 0 -> 0.3" | The layers it made; click one to select it |

## Parts

- **`crates/assistant`** (new): the agent loop, OpenAI client, tools, prompt and permission list.
- **Assistant panel** in `crates/ui-egui`: one entry in the panel registry, plus a toolbar button.
- **Tools**: about 20 purpose-made ones, grouped as look, select, adjust, layers, retouch, generate,
  and find/run any command. They all run through the same handler as PhotoCraft's control channel.
- **Generation**: PhotoCraft already has a generative layer type that stores several variations and
  survives transforms and PSD. Nothing fills it yet.
- **Keys**: macOS Keychain only, as in LightCraft.

## Models and cost

| Job | Model | Price per 1M tokens |
|---|---|---|
| Chat and tool use | GPT-6.2 Sol (same default as LightCraft) | $2 in, $0.10 cached, $10 out |
| Generated pixels | GPT-Image-2.6 Sunburst; Flare as the faster option | $8 image in, $30 image out |
| Selecting by name | SAM 3, on this Mac | Free |

Prices are from OpenAI's model pages on 18 December 2026. Rough estimates, to be measured in phases 1
and 2: a normal edit costs a few cents; each generated variation about $0.03 to $0.11 depending on
quality. The panel shows the cost of every reply, and generation starts with **one** variation, with a
"More" button, so cost stays predictable.

**What leaves the Mac:** the message, layer names, a 1024 px preview and, when generating, the area
around the selection. Never the original file. The app asks once before the first send.

## What already exists upstream

Checked on 18 December 2026:

- **Generative Fill, [PR 10903](https://github.com/storytold/photocraft/pull/10903)** (open): the fill
  command, mask, variations, background queue, consent and OpenAI connection. A trial merge into this
  fork conflicts in 15 files, so it needs adapting, but it saves writing that part from scratch.
  Its one recorded live test, with a different image model, reported poor blending, so quality is
  the main thing to prove.
- **Chat agent, [PR 18780](https://github.com/storytold/photocraft/pull/18780)** (open): layer and
  command edits only, no generation. Maintainers said a chat pane is outside what they build.
  So this assistant should be treated as a feature of this fork, not a future contribution.
- **Better selections, PRs [15300](https://github.com/storytold/photocraft/pull/15300) and
  [11832](https://github.com/storytold/photocraft/pull/11832)** (open): SAM 2.1 and InSPyReNet. SAM 3
  fits better here because it takes words, and it is already downloaded.
- **Upstream moves fast:** 127 commits since this fork's latest commit, which is from the same day. New code stays in
  its own crate with few touch points, so updates stay manageable.

## Build plan

Each phase ends with a version installed in Applications that you can try before the next starts.

### Phase 1: an assistant that edits

1. Port the chat engine from LightCraft into `crates/assistant`, with its tests and mock server.
2. Build the panel: conversation, key setup, model picker, Stop, cost, Allow / Deny card.
3. Write the look, select, adjust, layers, text, filter, crop and retouch tools.
4. One undo step per request; the permission list; a prompt written for layered editing.
5. Do it / Show me, plan-first for bigger jobs, the strength slider and hold to compare.
6. Three recipes that need no image model: clean up layers, portrait polish, social sizes (one
   artboard each, in the same document).
7. Test against the mock, then live with your key on real images.

**Done when:** ten everyday requests (listed below) work in the app, each undoes in one step, and the
original layer's pixels are unchanged after all of them.

### Phase 2: generative editing

**Status, 19 December 2026:** all items are built, item 5 last. The check that nothing outside the
mask changes is automatic and passes. Not yet done: judging the results on five real photos.

1. Adapt the engine and queue from PR 10903, keeping its author's credit, onto the existing
   generative layer type.
2. Connect GPT-Image-2.6, reusing the Assistant's key.
3. Add the tools: fill, replace background, expand, whole-image change, new image layer, choose or
   add a variation.
4. Improve joins: context around the selection, feathering, colour matching at the edge.
5. Only once quality is proven: reference pictures, AI Blend into Scene, and drawing on the image.
   OpenAI's marks and masks can't be used in the same request, so drawn edits are masked here.
6. Add the product shot and mockup recipes.
7. Also offer it without chat, as Edit > AI Fill.

**Done when:** add, replace, remove, expand and new-background each give a usable result on at least
4 of 5 test photos, judged by you, and nothing outside the mask changes (checked pixel by pixel).

### Phase 3: select anything by name

**Status, 19 December 2026:** built; see `docs/select-by-description.md`.

1. Run SAM 3 on this Mac's graphics chip, reading the copy LightCraft already downloaded (3.4 GB).
2. Add "select by description", and use it for Subject and Sky when the model is present.
3. Show progress and Cancel, the gap noted in LightCraft's backlog.

**Done when:** "the tree on the right", "her hair" and "the red car" select the right thing, and the
app still works normally without the model.

### Phase 4: finish

**Status, 19 December 2026:** all of it is built; see `docs/assistant.md`. The guide is in the panel
(**How it works**).

Conversation history, suggestion pills tailored to the open document, remembered preferences and
saved looks, changing text inside a photo, skin clean-up, better relighting, and a user guide.

### Ten test requests for phase 1

1. Make it warmer and a bit brighter.
2. Darken the sky.
3. Brighten the person, leave the rest.
4. Make it moody and cinematic.
5. Convert to black and white, but keep the red.
6. Remove the object I've selected.
7. Blur the background.
8. Add a title at the bottom in white.
9. Crop to 4:5 and centre the subject.
10. Rename and group my layers.

## Risks

| Risk | What we do |
|---|---|
| Generated parts don't blend | Prove quality first in phase 2, on real photos, before building more on top |
| Weak selections before phase 3 | The assistant checks each selection and says when it isn't sure; phase 3 can move before 2 |
| Fork drifts from upstream | Update once before phase 1, then between phases only |
| Cost surprises | Cost on every reply, one variation by default, a cap on steps per request |
| Wrong edit | Nothing destructive, one undo step, Allow / Deny on anything hard to take back |
| SAM 3 licence | Meta's SAM License covers the model; fine to use here, read it before sharing builds |

## Assumptions to correct if wrong

- OpenAI for both chat and images, as in LightCraft.
- For this fork only; nothing proposed upstream.
- Mac first; other systems and the web version keep working without the assistant.
