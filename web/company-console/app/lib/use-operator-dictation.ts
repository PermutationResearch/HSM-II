"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { isBooleanValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

type DictationResult = {
  transcript: string;
  rawTranscript?: string;
  cleaned?: boolean;
  sttProvider?: string;
};

type DictationResponse = {
  transcript?: string;
  rawTranscript?: string;
  cleaned?: boolean;
  sttProvider?: string;
  error?: string;
};

function parseDictationResponse(value: JsonValue): DictationResponse {
  if (!isRecordValue(value)) return {};
  return {
    transcript: isStringValue(value.transcript) ? value.transcript : undefined,
    rawTranscript: isStringValue(value.rawTranscript) ? value.rawTranscript : undefined,
    cleaned: isBooleanValue(value.cleaned) ? value.cleaned : undefined,
    sttProvider: isStringValue(value.sttProvider) ? value.sttProvider : undefined,
    error: isStringValue(value.error) ? value.error : undefined,
  };
}

type DictationJsonRequest = {
  companyId: string;
  transcript: string;
  persona?: string;
  taskTitle?: string;
  context?: string;
  destination: string;
};

/** Minimal Web Speech API surface (DOM lib types vary by TS target). */
type BrowserSpeechRecognition = {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((event: BrowserSpeechRecognitionEvent) => void) | null;
  onerror: ((event: BrowserSpeechRecognitionErrorEvent) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
};

type BrowserSpeechRecognitionEvent = {
  resultIndex: number;
  results: {
    length: number;
    [index: number]: { isFinal: boolean; 0?: { transcript?: string } };
  };
};

type BrowserSpeechRecognitionErrorEvent = {
  error: string;
};

type UseOperatorDictationOptions = {
  companyId: string;
  persona?: string;
  taskTitle?: string;
  context?: string;
  onTranscript: (text: string, meta?: DictationResult) => void;
  onError?: (message: string) => void;
  disabled?: boolean;
};

function speechRecognitionCtor(): (new () => BrowserSpeechRecognition) | null {
  // SAFETY: the browser speech constructors are optional vendor extensions absent from lib.dom.
  const w = globalThis.window as (Window & {
    SpeechRecognition?: new () => BrowserSpeechRecognition;
    webkitSpeechRecognition?: new () => BrowserSpeechRecognition;
  }) | undefined;
  if (!w) return null;
  return w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null;
}

export function useOperatorDictation(options: UseOperatorDictationOptions) {
  const { companyId, persona, taskTitle, context, onTranscript, onError, disabled } = options;
  const [listening, setListening] = useState(false);
  const [processing, setProcessing] = useState(false);
  const recognitionRef = useRef<BrowserSpeechRecognition | null>(null);
  const mediaRecorderRef = useRef<MediaRecorder | null>(null);
  const mediaChunksRef = useRef<BlobPart[]>([]);
  const browserFinalRef = useRef("");
  const modeRef = useRef<"browser" | "media">("media");

  const reportError = useCallback(
    (message: string) => {
      onError?.(message);
    },
    [onError],
  );

  const postDictation = useCallback(
    async (body: FormData | DictationJsonRequest): Promise<DictationResult | null> => {
      const init: RequestInit =
        body instanceof FormData
          ? { method: "POST", body }
          : {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify(body),
            };

      const res = await fetch("/api/operator-dictation", init);
      const json = parseDictationResponse(await res.json().catch(() => ({})));
      if (!res.ok) {
        throw new Error(json.error ?? `Dictation failed (${res.status})`);
      }
      return json.transcript ? { ...json, transcript: json.transcript } : null;
    },
    [],
  );

  const finalizeTranscript = useCallback(
    async (rawTranscript: string) => {
      const trimmed = rawTranscript.trim();
      if (!trimmed) return;
      setProcessing(true);
      try {
        const result = await postDictation({
          companyId,
          transcript: trimmed,
          persona,
          taskTitle,
          context,
          destination: "operator agent-chat composer",
        });
        if (result?.transcript) {
          onTranscript(result.transcript, result);
        }
      } catch (error) {
        reportError(error instanceof Error ? error.message : String(error));
      } finally {
        setProcessing(false);
      }
    },
    [companyId, context, onTranscript, persona, postDictation, reportError, taskTitle],
  );

  const stopMediaRecording = useCallback(async () => {
    const recorder = mediaRecorderRef.current;
    if (!recorder || recorder.state === "inactive") {
      setListening(false);
      return;
    }

    await new Promise<void>((resolve) => {
      recorder.onstop = () => resolve();
      recorder.stop();
    });

    const mime = recorder.mimeType || "audio/webm";
    const blob = new Blob(mediaChunksRef.current, { type: mime });
    mediaChunksRef.current = [];
    mediaRecorderRef.current = null;
    setListening(false);

    if (blob.size < 256) {
      reportError("Recording too short — try again.");
      return;
    }

    setProcessing(true);
    try {
      const form = new FormData();
      form.append("companyId", companyId);
      if (persona) form.append("persona", persona);
      if (taskTitle) form.append("taskTitle", taskTitle);
      if (context) form.append("context", context);
      form.append("destination", "operator agent-chat composer");
      form.append("audio", blob, "dictation.webm");

      const result = await postDictation(form);
      if (result?.transcript) {
        onTranscript(result.transcript, result);
      }
    } catch (error) {
      reportError(error instanceof Error ? error.message : String(error));
    } finally {
      setProcessing(false);
    }
  }, [companyId, context, onTranscript, persona, postDictation, reportError, taskTitle]);

  const stopListening = useCallback(() => {
    if (modeRef.current === "browser") {
      const recognition = recognitionRef.current;
      if (recognition) {
        recognition.stop();
      } else {
        const pending = browserFinalRef.current.trim();
        browserFinalRef.current = "";
        setListening(false);
        if (pending) void finalizeTranscript(pending);
      }
      return;
    }
    void stopMediaRecording();
  }, [finalizeTranscript, stopMediaRecording]);

  const startMediaRecording = useCallback(async () => {
    if (!navigator.mediaDevices?.getUserMedia) {
      throw new Error("Microphone capture is not available in this browser.");
    }

    modeRef.current = "media";
    mediaChunksRef.current = [];
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    let recorder: MediaRecorder;
    try {
      const mime = MediaRecorder.isTypeSupported("audio/webm;codecs=opus")
        ? "audio/webm;codecs=opus"
        : MediaRecorder.isTypeSupported("audio/mp4") ? "audio/mp4" : "";
      recorder = new MediaRecorder(stream, mime ? { mimeType: mime } : undefined);
    } catch (error) {
      stream.getTracks().forEach((track) => track.stop());
      throw error;
    }
    mediaRecorderRef.current = recorder;
    recorder.ondataavailable = (ev) => {
      if (ev.data.size > 0) mediaChunksRef.current.push(ev.data);
    };
    recorder.onerror = () => {
      stream.getTracks().forEach((t) => t.stop());
      reportError("Microphone recording failed.");
      setListening(false);
    };
    recorder.onstop = () => {
      stream.getTracks().forEach((t) => t.stop());
    };
    recorder.start();
    setListening(true);
  }, [reportError]);

  const startBrowserRecognition = useCallback(() => {
    const Ctor = speechRecognitionCtor();
    if (!Ctor) return false;

    modeRef.current = "browser";
    browserFinalRef.current = "";
    const recognition = new Ctor();
    recognitionRef.current = recognition;
    recognition.continuous = true;
    recognition.interimResults = true;
    recognition.lang = navigator.language || "en-US";

    recognition.onresult = (event: BrowserSpeechRecognitionEvent) => {
      for (let i = event.resultIndex; i < event.results.length; i += 1) {
        if (!event.results[i].isFinal) continue;
        browserFinalRef.current += event.results[i][0]?.transcript ?? "";
      }
    };

    recognition.onerror = (event: BrowserSpeechRecognitionErrorEvent) => {
      if (event.error === "aborted") return;
      reportError(`Speech recognition error: ${event.error}`);
      recognitionRef.current = null;
      setListening(false);
    };

    recognition.onend = () => {
      recognitionRef.current = null;
      setListening(false);
      const pending = browserFinalRef.current.trim();
      browserFinalRef.current = "";
      if (pending) void finalizeTranscript(pending);
    };

    recognition.start();
    setListening(true);
    return true;
  }, [finalizeTranscript, reportError]);

  const startListening = useCallback(async () => {
    if (disabled || listening || processing) return;
    try {
      if (typeof MediaRecorder !== "undefined" && typeof navigator.mediaDevices !== "undefined") {
        await startMediaRecording();
      } else if (!startBrowserRecognition()) {
        throw new Error("Microphone capture is not available in this browser.");
      }
    } catch (error) {
      setListening(false);
      reportError(error instanceof Error ? error.message : String(error));
    }
  }, [disabled, listening, processing, reportError, startBrowserRecognition, startMediaRecording]);

  const toggleListening = useCallback(() => {
    if (listening) stopListening();
    else void startListening();
  }, [listening, startListening, stopListening]);

  useEffect(() => {
    return () => {
      recognitionRef.current?.stop();
      if (mediaRecorderRef.current && mediaRecorderRef.current.state !== "inactive") {
        mediaRecorderRef.current.stop();
      }
    };
  }, []);

  return {
    listening,
    processing,
    busy: listening || processing,
    toggleListening,
    stopListening,
  };
}
