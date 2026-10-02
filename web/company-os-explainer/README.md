# Company OS explainer source kit

The final animation is the Remotion composition in
`web/remotion-company-console-ad/src/CompanyOSExplainer.tsx`. Render it from
that directory with `npm run render:explainer:local`; the scene script and
source references are collected in `storyboard.md`.

`npm run render:explainer:preview` creates a silent visual preview with
readable burned-in captions and a matching WebVTT sidecar. The final
`npm run render:explainer` command requires one human-recorded WAV take per
scene. `npm run render:explainer:runway` accepts one Runway-generated MP3 per
scene and exports a video with audible AAC narration and a WAV sidecar. Company
Console's `/workspace/openvid` surface can import a finished video as a
task-scoped workspace artifact.

Scene timing is measured from the provided audio before Remotion renders, so
the edit follows the narrator's pace instead of time-stretching to an estimate.
For a distinctly human performance, record the narrator in the in-house
noncommercial Openvid version and supply the scene WAVs. For generated speech,
place the scene MP3s in `out/company-os-runway-voice` and run
`COMPANY_OS_VOICE_SEGMENT_DIR="$PWD/out/company-os-runway-voice" npm run render:explainer:runway`.
The research notes and evidence boundary are in
`docs/research/2026-09-28-company-os-human-voiceover-speech-naturalness.md`.
