# Temporal attachments and audio lip sync (#74)

Built with GPT-6.1 Sol on the PR81 stack. Existing actions and audio files remain intact.

## Try it

1. Select the prop in the outliner. Open Properties → Object → Attachments and Lip Sync (Spanish: Uniones y sincronización labial).
2. At the desired frame, choose the target object and optionally its named bone. Press Attach Here. The prop keeps its current world pose and follows the target. Grip Offset edits its local translation.
3. Move to a later frame and press Release Here. The prop stays at the release pose even when seeking backwards and forwards. Choose another target and Attach Here to regrip. Delete removes an event. Parent, constraint and attachment dependency cycles are rejected.
4. Bake Attachments to New Copy creates a separate object with editable curves sampled at every integer frame in the scene range. The original object and its actions remain unchanged.
5. Import audio using the existing Audio command. In the same panel select the audio clip, a jaw bone or mouth morphs, then set Attack, Release and Jaw Angle. The saved default preset is Unity voice (0.8 attack, 0.45 release, 18 degrees).
6. Generate Lip Sync Copy creates a new object with an additional reusable action strip. Clip start and volume are respected. Existing audio, authored actions and expressions are retained. Mouth targets missing from the model produce an error.
7. Save, reopen, and use Undo/Redo to check events and settings. Generated curves can be edited in the curve editor; the generated action is also available under Actions (NLA).

The envelope uses per-frame RMS and per-channel zero crossings. Jaw uses the existing rotation axis X. Morph order is open, round, wide; choose at most those three for meaningful viseme output. Weights stay within 0–1 and their sum does not exceed one. This is an audio envelope heuristic, not speech recognition.

Release poses are captured when authoring the release event. Changing earlier animation later does not silently rewrite that captured pose. Attached object transforms override its own world transform while the event is active; its bone and morph animation continues. Attachment baking samples integer frames, with linear interpolation between them. No phone hardware testing is claimed.
