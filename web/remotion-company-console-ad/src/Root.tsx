import React from "react";
import { Composition } from "remotion";
import { CompanyConsoleAd } from "./CompanyConsoleAd";
import { CompanyOSExplainer as CompanyOSExplainerV1 } from "./CompanyOSExplainer";
import { CompanyOSExplainerProduct } from "./explainer/CompanyOSExplainerProduct";
import { CompanyOSKeynote } from "./keynote/CompanyOSKeynote";
import { CompanyOSV3 } from "./v3/CompanyOSV3";
import { CompanyOSV4, V4_TOTAL_FRAMES } from "./v4/CompanyOSV4";
import { CompanyOSV5, V5_TOTAL_FRAMES } from "./v5/CompanyOSV5";
import { CompanyOSV6 } from "./v6/CompanyOSV6";
import { CompanyOSV7 } from "./v7/CompanyOSV7";
import { CompanyOSV8 } from "./v8/CompanyOSV8";
import { CompanyOSV9 } from "./v9/CompanyOSV9";
import { CompanyOSV10 } from "./v10/CompanyOSV10";
import { V10_DURATION_FRAMES } from "./v10/timeline";
import { CompanyOSV11 } from "./v11/CompanyOSV11";
import { V11_DURATION_FRAMES } from "./v11/timeline";
import { CompanyOSV12 } from "./v12/CompanyOSV12";
import { V12_DURATION_FRAMES } from "./v12/timeline";
import { CompanyOSV13 } from "./v13/CompanyOSV13";
import { V13_DURATION_FRAMES } from "./v13/timeline";
import { CompanyOSV14 } from "./v14/CompanyOSV14";
import { V14_DURATION_FRAMES } from "./v14/timeline";
import { CompanyOSV15, V15_DURATION_FRAMES } from "./v15/CompanyOSV15";
import { CompanyOSV16 } from "./v16/CompanyOSV16";
import { V16_DURATION_FRAMES } from "./v16/timeline";
import { CompanyOSV17, V17_DURATION_FRAMES, V17_FPS } from "./v17/CompanyOSV17";
import { V8_DURATION_FRAMES } from "./v8/timeline";
import { V7_DURATION_FRAMES } from "./v7/timeline";
import { V6_DURATION_FRAMES } from "./v6/timeline";
import { V3_DURATION_FRAMES, V3_FPS } from "./v3/timeline";
import { COMPANY_OS_EXPLAINER_DURATION_FRAMES, EXPLAINER_FPS } from "./companyOsExplainerTimeline";
import { COMPOSITION_DURATION_FRAMES } from "./outroConstants";

export const RemotionRoot: React.FC = () => {
  return (
    <>
      <Composition
        id="CompanyConsoleAd"
        component={CompanyConsoleAd}
        durationInFrames={COMPOSITION_DURATION_FRAMES}
        fps={30}
        width={1080}
        height={1920}
        defaultProps={{
          headline: "Put your company on intelligent autopilot.",
          subline:
            "AI agents carry the work—tasks, memory, goals, and playbooks in one intelligence layer.\n\nYou stay CEO: step in from the inbox when judgment matters.",
          prompt:
            "Have agents run this initiative—sync goals, memory, and tasks so nothing lives in a silo",
        }}
      />
      <Composition
        id="CompanyOSExplainer"
        component={CompanyOSExplainerProduct}
        durationInFrames={COMPANY_OS_EXPLAINER_DURATION_FRAMES}
        fps={EXPLAINER_FPS}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSKeynote"
        component={CompanyOSKeynote}
        durationInFrames={COMPANY_OS_EXPLAINER_DURATION_FRAMES}
        fps={EXPLAINER_FPS}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV3"
        component={CompanyOSV3}
        durationInFrames={V3_DURATION_FRAMES}
        fps={V3_FPS}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV4"
        component={CompanyOSV4}
        durationInFrames={V4_TOTAL_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV5"
        component={CompanyOSV5}
        durationInFrames={V5_TOTAL_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV6"
        component={CompanyOSV6}
        durationInFrames={V6_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV7"
        component={CompanyOSV7}
        durationInFrames={V7_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV8"
        component={CompanyOSV8}
        durationInFrames={V8_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV9"
        component={CompanyOSV9}
        durationInFrames={V7_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV10"
        component={CompanyOSV10}
        durationInFrames={V10_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV11"
        component={CompanyOSV11}
        durationInFrames={V11_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV12"
        component={CompanyOSV12}
        durationInFrames={V12_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV13"
        component={CompanyOSV13}
        durationInFrames={V13_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV14"
        component={CompanyOSV14}
        durationInFrames={V14_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV15"
        component={CompanyOSV15}
        durationInFrames={V15_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV16"
        component={CompanyOSV16}
        durationInFrames={V16_DURATION_FRAMES}
        fps={30}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSV17"
        component={CompanyOSV17}
        durationInFrames={V17_DURATION_FRAMES}
        fps={V17_FPS}
        width={1920}
        height={1080}
      />
      <Composition
        id="CompanyOSExplainerV1"
        component={CompanyOSExplainerV1}
        durationInFrames={COMPANY_OS_EXPLAINER_DURATION_FRAMES}
        fps={EXPLAINER_FPS}
        width={1920}
        height={1080}
      />
    </>
  );
};
