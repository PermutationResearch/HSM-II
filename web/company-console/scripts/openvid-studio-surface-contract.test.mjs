import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("Openvid Studio is reachable from the workspace directory and breadcrumb", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const page = read("app/workspace/openvid/page.tsx");

  assert.match(shell, /\/workspace\/openvid/);
  assert.match(shell, /Video studio|Video Studio|Presentation studio/);
  assert.match(page, /OpenvidStudioPanel/);
});

test("Openvid Studio launches a user-visible external tab and keeps capture user-mediated", () => {
  const component = read("app/components/workspace/OpenvidStudioPanel.tsx");

  assert.match(component, /OPENVID_STUDIO_URL/);
  assert.match(component, /<iframe/);
  assert.match(component, /allow=\{`camera \$\{recorderOrigin\}; microphone \$\{recorderOrigin\}; display-capture \$\{recorderOrigin\}; fullscreen \$\{recorderOrigin\}`\}/);
  assert.match(component, /data-testid="openvid-editor-embed"/);
  assert.match(component, /target="_blank"/);
  assert.match(component, /rel="noopener noreferrer"/);
  assert.match(component, /asks for capture permission/);
  assert.match(component, /does not start capture/);
  // Camera, microphone, and screen capture stay inside Openvid's own origin.
  assert.doesNotMatch(component, /getUserMedia|getDisplayMedia|MediaRecorder/);
});

test("Openvid route grants media permissions to Takeframe and Openvid origins", () => {
  const config = read("next.config.mjs");

  assert.match(config, /source: "\/workspace\/openvid"/);
  assert.match(config, /camera=\(self "https:\/\/openvid\.dev" "http:\/\/localhost:3210"\)/);
  assert.match(config, /microphone=\(self "https:\/\/openvid\.dev" "http:\/\/localhost:3210"\)/);
  assert.match(config, /display-capture=\(self "https:\/\/openvid\.dev" "http:\/\/localhost:3210"\)/);
  assert.match(config, /camera=\(\), microphone=\(self\)/);
});

test("Openvid Studio validates and imports one selected export through workspace upload", () => {
  const component = read("app/components/workspace/OpenvidStudioPanel.tsx");
  const model = read("app/lib/openvid-studio-model.ts");

  assert.match(component, /validateOpenvidVideo/);
  assert.match(component, /uploadWorkspaceDocument/);
  assert.match(component, /getOpenvidUploadPlan/);
  assert.match(component, /data-testid="openvid-upload-dropzone"/);
  assert.match(component, /Import to Company OS/);
  assert.match(component, /governed, task-scoped workspace path/);
  assert.match(model, /autoIndex: false/);
});

test("GSS scenes are authored, previewed, and recorded locally and staged through the existing import", () => {
  const studio = read("app/components/workspace/OpenvidStudioPanel.tsx");
  const panel = read("app/components/workspace/GssScenePanel.tsx");

  assert.match(studio, /<GssScenePanel canRecord=\{!!selectedTask\} onRecordingReady=\{chooseFile\} \/>/);
  assert.match(panel, /import\("gss-lang"\)/);
  assert.match(panel, /gss\.mount\(canvasRef\.current, source\)/);
  assert.match(panel, /validateGssSource\(source, gss\.compile\)/);
  assert.match(panel, /data-testid="gss-diagnostics"/);
  assert.match(panel, /data-testid="gss-source-input"/);
  assert.match(panel, /data-testid="gss-preview-canvas"/);
  assert.match(panel, /data-testid="gss-record-button"/);
  assert.match(panel, /data-testid="gss-download-timeline"/);
  assert.match(panel, /data-testid="gss-playground-button"/);
  assert.match(panel, /GSS_DOCS_URL/);
  // Recording is of the page's own canvas, never the user's screen or devices.
  assert.match(panel, /canvas\.captureStream/);
  assert.doesNotMatch(panel, /getUserMedia|getDisplayMedia/);
  // The recorded take is not uploaded here; the studio's import button owns the mutation.
  assert.doesNotMatch(panel, /uploadWorkspaceDocument|fetch\(/);
});
