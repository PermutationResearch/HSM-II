# Making the Company OS explainer voice-over feel human

**Research date:** 2026-09-28  
**Question:** What evidence can guide a more natural, human-sounding Company OS explainer voice-over?  
**Scope:** One primary TTS paper and practical recommendations for this explainer. This is not an evaluation of the current voice track.

## Primary paper and measured findings

Li, Yinghao Aaron, Cong Han, Vinay S. Raghavan, Gavin Mischler, and Nima Mesgarani. “StyleTTS 2: Towards Human-Level Text-to-Speech through Style Diffusion and Adversarial Training with Large Speech Language Models.” arXiv:2306.07691v2, 2023; published at NeurIPS 2023. [Paper (HTML, v2)](https://arxiv.org/html/2306.07691v2) · [abstract and version record](https://arxiv.org/abs/2306.07691v2) · [DOI](https://doi.org/10.48550/arXiv.2306.07691).

The paper treats speaking style as a learned latent variable, sampled in response to text. The authors describe this style as carrying characteristics beyond the words themselves, including prosody, lexical stress, formant transitions, and speaking rate (§3.2.2). Their approach also separates acoustic style from prosodic style and predicts duration, pitch, and energy. This points to timing and prosody as part of natural delivery. The paper does not test whether changing global playback rate alone helps, so a slower render should not be presented as a research-backed substitute for expressive speech generation.

The authors assessed naturalness with comparative mean opinion scores (CMOS), where positive values favor StyleTTS 2 over the comparison audio. Native English-speaking participants in the United States rated the samples; the paper defines naturalness as whether speech sounds like it came from a human native American English speaker. It reports:

| Evaluation set | Comparison | Naturalness CMOS | Paper’s result |
| --- | --- | ---: | --- |
| LJSpeech, single speaker | Human ground-truth recording | +0.28 | Favored StyleTTS 2; p = 0.021 |
| VCTK, multiple speakers | Human ground-truth recording | −0.02 | No significant difference; p = 0.628 |

These are the authors’ reported listening-test results, not measurements reproduced here. The paper itself cautions against reading the LJSpeech result as a general claim that synthetic speech is more human: isolated source clips may be fragments of longer audiobook passages, and losing their narrative context may make the reference human recordings sound less natural (§5.1 and §6). The VCTK result is the cleaner support for “human-level” naturalness in this paper: listeners did not reliably distinguish the generated samples from the human references on that dataset.

## Application to this explainer

These are practical recommendations informed by the paper, not findings tested by it:

1. **Prefer a real narrator when the goal is unmistakably human delivery.** If the voice must be synthetic, use a neural TTS system with expressive prosody or style controls. StyleTTS 2’s measured results belong to its trained model and benchmark setup; they do not imply that changing macOS `say` rate or adding punctuation will reproduce them.
2. **Write for the ear.** Use direct, conversational sentences, contractions where they fit, varied sentence lengths, and one idea per breath. Mark meaningful emphasis and pauses in the script. Avoid adding filler words as a shortcut to sounding human.
3. **Let speech set the edit.** Generate or record the voice first, then align scene changes and animation to natural phrase endings. Avoid compressing complete clips to hit fixed scene durations; for the current explainer, especially review the closing line that needed the largest speed increase. Re-record or re-synthesize if it does not fit comfortably.
4. **Choose takes by listening, not by waveform shape alone.** Compare a few complete takes with the visuals and music at normal listening level. Ask listeners from the intended audience to rate naturalness and note any line that sounds rushed, over-emphasized, or detached from the scene. Repeat the comparison after revisions; one person’s preference is not a benchmark result.

## Production follow-up

The earlier Kokoro take was assembled from sentence-sized clips. A later attempt to generate one scene-level Apple Flo take returned zero audio samples on the production host, so that path is not verified. The current preview uses estimated speaking times and has no audio track. The final workflow accepts a recorded take per scene, measures the take durations, and builds the cut to the performance; caption positions are still estimated from syllables and punctuation rather than forced alignment.

The user judged the synthetic voice as not sounding human. Use a real narrator recording in the user's noncommercial Openvid version for unmistakably human delivery. The output of macOS `say` and other TTS voices must be labeled synthetic and auditioned before use; do not claim that a model or punctuation change makes the voice human.

## Evidence boundary

The paper demonstrates that a particular expressive TTS architecture can approach human ratings on two English speech benchmarks. It does not compare human narration with the current Company OS explainer voice, test macOS `say`, or measure whether post-hoc time-stretching improves naturalness. The specific advice above is a production recommendation, not a reported experimental effect. The paper’s HTML v2 was read directly from arXiv on 2026-09-28. An arXiv API request from the shell failed because the host could not be resolved; no result from that failed request was used.
