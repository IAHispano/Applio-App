"use client";

import { FileText, Sparkles, Type, Upload } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import AudioWavePlayer from "@/components/AudioWavePlayer";
import ConversionParameters from "@/components/ConversionParameters";
import ConversionStatusCard from "@/components/ConversionStatusCard";
import {
  Alert,
  Badge,
  Card,
  CardHeader,
  CustomSelect,
  FileInput,
  FormField,
  SegmentedControl,
  SliderField,
} from "@/components/ui";
import VoiceModelCard from "@/components/VoiceModelCard";
import {
  apiGet,
  apiSend,
  cachedModels,
  errMsg,
  fetchModels,
  fileBasename,
  onModelsChanged,
  outputUrl,
  postForm,
} from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { matchIndex } from "@/lib/model-index";
import { SETTING_HELP } from "@/lib/setting-help";
import { useConversionParameters } from "@/lib/useConversionParameters";
import { usePersistentJob } from "@/lib/useJob";
import { useSpeakers } from "@/lib/useSpeakers";
import { useWorkspaceState } from "@/lib/workspace-state";

interface Voice {
  shortName: string;
  friendlyName: string;
  gender: string;
  locale: string;
}

interface NativeTtsSpeaker {
  id: string | number;
  name: string;
  languages?: string[];
}

interface NativeTtsOptions {
  languages?: string[];
  speakers?: NativeTtsSpeaker[];
  default_speakers?: Record<string, string | number>;
}

type TtsMode = "edge-rvc" | "edge-hsvc" | "hsvc-native";
type NativeVoiceSource = "default" | "custom" | "oneshot";

export default function TtsForm() {
  const [voices, setVoices] = useWorkspaceState<Voice[]>("TtsForm:components:voices", []);
  const [models, setModels] = useWorkspaceState<string[]>(
    "TtsForm:components:models",
    () => cachedModels()?.models ?? [],
  );
  const { t } = useI18n();
  const [ttsMode, setTtsMode] = useWorkspaceState<TtsMode>("TtsForm:components:ttsMode", "edge-rvc");
  const [hsttsVoiceSource, setHsttsVoiceSource] = useWorkspaceState<NativeVoiceSource>(
    "TtsForm:components:hsttsVoiceSource",
    "default",
  );
  const [hsttsLanguage, setHsttsLanguage] = useWorkspaceState("TtsForm:components:hsttsLanguage", "en");
  const [hsttsSpeaker, setHsttsSpeaker] = useWorkspaceState("TtsForm:components:hsttsSpeaker", "");
  const [hsttsSteps, setHsttsSteps] = useWorkspaceState("TtsForm:components:hsttsSteps", 12);
  const [hsttsRefFile, setHsttsRefFile] = useWorkspaceState<File | null>(
    "TtsForm:components:hsttsRefFile",
    null,
  );
  const [nativeOptions, setNativeOptions] = useState<NativeTtsOptions>({});
  const [text, setText] = useWorkspaceState("TtsForm:components:text", "");
  const [file, setFile] = useWorkspaceState<File | null>("TtsForm:components:file", null);
  const [textSource, setTextSource] = useWorkspaceState<"write" | "upload">(
    "TtsForm:components:textSource",
    "write",
  );
  const [voice, setVoice] = useWorkspaceState("TtsForm:components:voice", "");
  const [rate, setRate] = useWorkspaceState("TtsForm:components:rate", 0);
  const [pthPath, setPthPath] = useWorkspaceState("TtsForm:components:pthPath", "");
  const [indexes, setIndexes] = useWorkspaceState<string[]>(
    "TtsForm:components:indexes",
    () => cachedModels()?.indexes ?? [],
  );
  const [indexPath, setIndexPath] = useWorkspaceState("TtsForm:components:indexPath", "");
  const conversion = useConversionParameters(pthPath);
  // Latest conversion values for callbacks that must not depend on them.
  const conversionValuesRef = useRef(conversion.values);
  conversionValuesRef.current = conversion.values;
  const primedRef = useRef("");
  const [sid, setSid] = useWorkspaceState("TtsForm:components:sid", 0);
  const { jobId, setJobId, activity } = usePersistentJob("tts");
  const { job, error, setError, stop } = activity;
  const awaitingJob = Boolean(jobId && !job && !error);
  const [busy, setBusy] = useState(false);
  const [voicesError, setVoicesError] = useState("");

  const speakers = useSpeakers(pthPath);

  useEffect(() => {
    if (!speakers.includes(sid)) setSid(0);
  }, [speakers, sid, setSid]);

  const handleModelSelect = useCallback(
    (selected: string, idxList: string[]) => {
      setPthPath(selected);
      setIndexPath(matchIndex(selected, idxList));
      setSid(0);
      if (selected) {
        primedRef.current = selected;
        void apiSend("/api/models/preload", "POST", {
          pthPath: selected,
          prime: true,
          params: {
            ...conversionValuesRef.current,
            pthPath: selected,
            indexPath: matchIndex(selected, idxList),
            sid: 0,
            exportFormat: "WAV",
          },
        }).catch(() => {});
      }
    },
    [setSid, setPthPath, setIndexPath],
  );

  // Warm a model restored from presets, so the first conversion does not sit
  // on model loading.
  // biome-ignore lint/correctness/useExhaustiveDependencies: prime once per selected model
  useEffect(() => {
    if (!conversion.loaded || !pthPath || primedRef.current === pthPath) return;
    primedRef.current = pthPath;
    void apiSend("/api/models/preload", "POST", {
      pthPath,
      prime: true,
      params: {
        ...conversionValuesRef.current,
        pthPath,
        indexPath: matchIndex(pthPath, indexes),
        sid: 0,
        exportFormat: "WAV",
      },
    }).catch(() => {});
  }, [conversion.loaded, pthPath]);

  function handleUnloadModel() {
    setPthPath("");
    setIndexPath("");
    setSid(0);
  }

  const loadModels = useCallback(
    (force = true) => {
      fetchModels(force)
        .then((m) => {
          setModels(m.models);
          setIndexes(m.indexes);
          if (m.models.length > 0 && !pthPath) handleModelSelect(m.models[0], m.indexes);
        })
        .catch(() => {});
    },
    [pthPath, handleModelSelect, setModels, setIndexes],
  );

  // biome-ignore lint/correctness/useExhaustiveDependencies: initial model fetch
  useEffect(() => {
    apiGet<{ voices: Voice[] }>("/api/tts/voices")
      .then((v) => {
        setVoices(v.voices);
        if (v.voices[0]) setVoice((current) => current || v.voices[0].shortName);
      })
      .catch((e) => setVoicesError(errMsg(e)));
    loadModels(false);
  }, []);

  useEffect(() => {
    if (ttsMode !== "hsvc-native") return;
    const decoderQuery =
      hsttsVoiceSource === "custom" && pthPath ? `?decoder=${encodeURIComponent(pthPath)}` : "";
    let cancelled = false;
    apiGet<NativeTtsOptions>(`/api/tts/native-options${decoderQuery}`, { ttlMs: 10_000 })
      .then((opts) => {
        if (cancelled) return;
        setNativeOptions(opts || {});
        const langs = opts?.languages?.length ? opts.languages : ["en"];
        const resolvedLang = langs.includes(hsttsLanguage) ? hsttsLanguage : langs[0];
        if (resolvedLang !== hsttsLanguage) setHsttsLanguage(resolvedLang);
        const list = (opts?.speakers || []).filter(
          (s) => hsttsVoiceSource !== "default" || !s.languages?.length || s.languages.includes(resolvedLang),
        );
        const ids = list.map((s) => String(s.id));
        if (list.length > 0 && !ids.includes(hsttsSpeaker)) {
          const defSpk = opts?.default_speakers?.[resolvedLang];
          const matched = list.find((s) => s.name === defSpk || String(s.id) === String(defSpk));
          setHsttsSpeaker(String(matched ? matched.id : list[0].id));
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [ttsMode, hsttsVoiceSource, pthPath, hsttsLanguage, hsttsSpeaker, setHsttsLanguage, setHsttsSpeaker]);

  useEffect(() => {
    const unsubscribe = onModelsChanged((models) => {
      setModels(models.models);
      setIndexes(models.indexes);
    });
    const onFocus = () => loadModels(false);
    window.addEventListener("focus", onFocus);
    return () => {
      unsubscribe();
      window.removeEventListener("focus", onFocus);
    };
  }, [loadModels, setIndexes, setModels]);

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (busy || awaitingJob || job?.status === "queued" || job?.status === "running") return;
    if (!conversion.loaded) {
      setError(t("Loading model settings…"));
      return;
    }
    setError("");
    if (!text && !file) {
      setError(t("Enter text or upload a .txt file."));
      return;
    }
    const isNative = ttsMode === "hsvc-native";
    if (isNative && hsttsVoiceSource === "oneshot" && !hsttsRefFile) {
      setError(t("Upload a 3–10 s reference audio clip for One-Shot TTS."));
      return;
    }
    setBusy(true);
    try {
      const fd = new FormData();
      fd.append("ttsMode", ttsMode);
      fd.append("ttsText", text);
      if (file) fd.append("txt_file", file);
      fd.append("ttsVoice", isNative ? "" : voice);
      fd.append("ttsRate", String(rate));
      fd.append("pthPath", isNative && hsttsVoiceSource !== "custom" ? "" : pthPath);
      fd.append("indexPath", isNative ? "" : indexPath);
      if (isNative) {
        fd.append("hsttsVoiceSource", hsttsVoiceSource);
        fd.append("hsttsLanguage", hsttsLanguage || "en");
        if (hsttsVoiceSource !== "oneshot" && hsttsSpeaker) {
          fd.append("hsttsSpeaker", hsttsSpeaker);
        }
        fd.append("hsttsSteps", String(hsttsSteps));
        if (hsttsVoiceSource === "oneshot" && hsttsRefFile) {
          fd.append("ref_audio", hsttsRefFile);
        }
      }
      for (const [key, value] of Object.entries(conversion.values)) {
        fd.append(key, String(value));
      }
      fd.append("sid", String(sid));
      const { jobId: id } = await postForm<{ jobId: string }>("/api/tts", fd);
      setJobId(id);
    } catch (err) {
      setError(errMsg(err) || t("Submit failed"));
    } finally {
      setBusy(false);
    }
  }

  const isNative = ttsMode === "hsvc-native";
  const needsVoiceModel = !isNative || hsttsVoiceSource === "custom";
  const nativeLanguages = nativeOptions.languages?.length ? nativeOptions.languages : ["en"];
  const nativeSpeakers = (nativeOptions.speakers || []).filter(
    (s) => hsttsVoiceSource !== "default" || !s.languages?.length || s.languages.includes(hsttsLanguage),
  );
  const disabledReason = !conversion.loaded
    ? t("Loading model settings…")
    : isNative && hsttsVoiceSource === "oneshot" && !hsttsRefFile
      ? t("Upload a 3–10 s reference audio clip for One-Shot TTS.")
      : needsVoiceModel && !pthPath
        ? t("Select a voice model.")
        : !text.trim() && !file
          ? t("Enter text or upload a .txt file.")
          : "";
  const resultModel = job?.params?.pthPath;

  return (
    <div className="space-y-4">
      <form onSubmit={onSubmit} className="card-stack">
        <Card className="space-y-3">
          <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
            <div>
              <h2 className="text-sm font-semibold text-[var(--heading)] m-0">{t("Speech Engine")}</h2>
              <p className="field-help m-0 mt-0.5">{t(SETTING_HELP.ttsMode)}</p>
            </div>
            <SegmentedControl
              value={ttsMode}
              onChange={setTtsMode}
              ariaLabel={t("Speech Engine")}
              options={[
                { value: "edge-rvc", label: t("Edge TTS + RVC") },
                { value: "edge-hsvc", label: t("Edge TTS + HSVC") },
                { value: "hsvc-native", label: t("Native HSVC"), icon: Sparkles },
              ]}
            />
          </div>
          {isNative && (
            <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3 pt-2 border-t border-[var(--border)]">
              <span className="text-xs font-medium text-[var(--muted)]">{t("Native Voice Source")}</span>
              <SegmentedControl
                value={hsttsVoiceSource}
                onChange={setHsttsVoiceSource}
                ariaLabel={t("Native Voice Source")}
                options={[
                  { value: "default", label: t("Default Voices") },
                  { value: "custom", label: t("Custom Model (Trained)") },
                  { value: "oneshot", label: t("One-Shot (Reference Audio)") },
                ]}
              />
            </div>
          )}
        </Card>

        <div className={`grid grid-cols-1 ${needsVoiceModel ? "xl:grid-cols-2" : ""} card-grid`}>
          {/* Card 1: Speech Synthesis Source */}
          <Card as="section" className="space-y-4">
            <CardHeader
              icon={<FileText size={18} className="text-white" />}
              title={t("Speech Synthesis Source")}
              step={1}
              description={t(
                isNative
                  ? "Synthesize 48 kHz speech directly offline with Native HSVC (HSTTS)."
                  : "Enter text or upload a text file to synthesize speech before voice conversion.",
              )}
              action={
                !isNative ? (
                  <Badge variant="neutral" size="sm">
                    {voices.length} {t("voices available")}
                  </Badge>
                ) : (
                  <Badge variant="info" size="sm">
                    HSTTS V5
                  </Badge>
                )
              }
            />
            {voicesError && !isNative && (
              <Alert variant="error" onDismiss={() => setVoicesError("")}>
                {voicesError}
              </Alert>
            )}

            <div className="space-y-3">
              <SegmentedControl
                value={textSource}
                onChange={(v) => {
                  setTextSource(v);
                  if (v === "write") setFile(null);
                  else setText("");
                }}
                ariaLabel={t("Text source")}
                options={[
                  { value: "write", label: t("Write text"), icon: Type },
                  { value: "upload", label: t("Upload file"), icon: Upload },
                ]}
              />
              {textSource === "write" ? (
                <FormField
                  label={t("Text to Synthesize")}
                  htmlFor="tts-text-input"
                  description={t(SETTING_HELP.ttsText)}
                >
                  <textarea
                    id="tts-text-input"
                    rows={5}
                    value={text}
                    onChange={(e) => setText(e.target.value)}
                    placeholder={t("Hello, this is Applio.")}
                    className="w-full resize-y rounded-xl border border-[var(--border)] bg-[var(--input-bg)] px-3.5 py-3 text-[var(--text)]"
                    aria-describedby={`${"tts-text-input"}-desc`}
                  />
                </FormField>
              ) : (
                <FormField
                  label={t("Text file")}
                  htmlFor="tts-file-input"
                  description={t(SETTING_HELP.textFile)}
                >
                  <FileInput id="tts-file-input" accept=".txt" onFileSelect={setFile} />
                </FormField>
              )}

              {isNative ? (
                <div className="space-y-4 pt-2">
                  {hsttsVoiceSource === "oneshot" && (
                    <FormField
                      label={t("Reference Audio (3–10 s target voice)")}
                      htmlFor="tts-hstts-ref-audio"
                      description={t("Upload a 3–10 s clip to clone its timbre and prosody.")}
                    >
                      <FileInput
                        id="tts-hstts-ref-audio"
                        accept="audio/*,.wav,.mp3,.flac,.ogg,.m4a"
                        onFileSelect={setHsttsRefFile}
                      />
                    </FormField>
                  )}
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                    <FormField label={t("Native TTS Language")} htmlFor="tts-hstts-lang">
                      <CustomSelect
                        id="tts-hstts-lang"
                        value={hsttsLanguage}
                        onChange={(e) => setHsttsLanguage(e.target.value)}
                        className="w-full mt-1"
                      >
                        {nativeLanguages.map((code) => (
                          <option key={code} value={code}>
                            {code.toUpperCase()}
                          </option>
                        ))}
                      </CustomSelect>
                    </FormField>
                    {hsttsVoiceSource !== "oneshot" && (
                      <FormField label={t("Native Speaker")} htmlFor="tts-hstts-speaker">
                        <CustomSelect
                          id="tts-hstts-speaker"
                          value={hsttsSpeaker}
                          onChange={(e) => setHsttsSpeaker(e.target.value)}
                          className="w-full mt-1"
                        >
                          {nativeSpeakers.length > 0 ? (
                            nativeSpeakers.map((s) => (
                              <option key={String(s.id)} value={String(s.id)}>
                                {s.name} ({s.id})
                              </option>
                            ))
                          ) : (
                            <option value="0">0</option>
                          )}
                        </CustomSelect>
                      </FormField>
                    )}
                  </div>
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                    <SliderField
                      id="tts-hstts-steps"
                      label={t("Sampling Steps")}
                      value={hsttsSteps}
                      min={4}
                      max={32}
                      step={1}
                      onChange={setHsttsSteps}
                      description={t(SETTING_HELP.hsttsSteps)}
                    />
                    <SliderField
                      id="tts-speaking-rate"
                      label={t("TTS Speed")}
                      value={rate}
                      min={-100}
                      max={100}
                      step={1}
                      unit="%"
                      onChange={setRate}
                      description={t(SETTING_HELP.ttsSpeed)}
                    />
                  </div>
                </div>
              ) : (
                <div className="grid grid-cols-1 md:grid-cols-2 gap-4 pt-2">
                  <FormField label={t("Reading voice")} htmlFor="tts-voice-select">
                    <CustomSelect
                      id="tts-voice-select"
                      value={voice}
                      onChange={(e) => setVoice(e.target.value)}
                      className="w-full mt-1"
                      searchable
                      description={t("Spoken voice that reads your text and sets pronunciation and accent.")}
                      options={voices.map((v) => ({
                        value: v.shortName,
                        label: `${v.friendlyName} (${v.gender})`,
                      }))}
                    />
                  </FormField>

                  <div>
                    <SliderField
                      id="tts-speaking-rate"
                      label={t("TTS Speed")}
                      value={rate}
                      min={-100}
                      max={100}
                      step={1}
                      unit="%"
                      onChange={setRate}
                      description={t(SETTING_HELP.ttsSpeed)}
                    />
                  </div>
                </div>
              )}
            </div>
          </Card>

          {needsVoiceModel && (
            <VoiceModelCard
              step={2}
              title={t("Target voice")}
              description={t(
                isNative
                  ? "Select your fine-tuned HSVC voice checkpoint."
                  : "Voice model applied to the synthesized speech.",
              )}
              models={models}
              selectedModel={pthPath}
              indexes={indexes}
              indexPath={indexPath}
              indexSelectId="tts-index-file"
              onSelect={(selected) => handleModelSelect(selected, indexes)}
              onUnload={handleUnloadModel}
              onRefresh={loadModels}
              onOpen={() => loadModels(false)}
              onIndexChange={setIndexPath}
              speakers={speakers}
              sid={sid}
              onSpeakerChange={setSid}
            />
          )}
        </div>

        <ConversionParameters
          step={3}
          idPrefix="tts"
          cleanupStage="output"
          simplified
          values={conversion.values}
          setters={conversion.setters}
          onReset={conversion.reset}
        />

        <ConversionStatusCard
          label={t("Convert Speech")}
          disabledReason={disabledReason}
          pending={busy ? "submitting" : awaitingJob ? "loading" : undefined}
          job={job}
          onStop={stop}
          error={error}
          onDismissError={() => setError("")}
          failureMessage={t("Speech conversion failed.")}
          missingOutput={
            job?.status === "done" && !job.outputFile
              ? t("TTS finished but no output file was found.")
              : undefined
          }
        />
        {job?.outputFile && job.status === "done" && (
          <AudioWavePlayer
            key={job.id}
            src={outputUrl(job.outputFile)}
            resultLabel={t("Synthesized Speech Output")}
            title={fileBasename(
              typeof resultModel === "string" && resultModel ? resultModel : "speech",
            ).replace(/\.(pth|onnx)$/i, "")}
            filename={fileBasename(job.outputFile)}
          />
        )}
      </form>
    </div>
  );
}
