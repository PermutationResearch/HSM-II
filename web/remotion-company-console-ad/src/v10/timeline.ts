/**
 * V7's measured Kokoro timeline (af_heart, speed 0.95) with the "hundreds" scene
 * extended by 120 frames: public/company-os-v10/voiceover.wav is the V7 voice with
 * 1.5 s of silence spliced into the pause after "tools," (at 21.233 s) and 2.5 s
 * after the line (at 23.567 s). Scene-4 sentence times were re-measured on the
 * spliced file with ffmpeg silencedetect.
 */
export const V10_FPS = 30;
export const V10_SCENE_FRAMES = [128,106,142,207,244,200,76,194,174,161,220,142,206] as const;
export const V10_SCENE_STARTS = [0,128,234,376,583,827,1027,1103,1297,1471,1632,1852,1994] as const;
/** Frame, relative to the scene start, at which each sentence begins and ends. */
export const V10_SENTENCE_STARTS = [[8],[8],[8,77],[8],[10,104],[8],[8],[8],[8],[8,61],[8],[8],[8,50]] as const;
export const V10_SENTENCE_ENDS = [[112],[90],[69,126],[190],[50,151],[183],[59],[178],[157],[52,144],[204],[126],[42,110]] as const;
export const V10_DURATION_FRAMES = 2200;
