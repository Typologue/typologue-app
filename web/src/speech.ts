import type {Sentence, Unit} from "./bridge";

let active: SpeechSynthesisUtterance | undefined;

function voiceFor(language: string) {
  const base = language.split("-")[0];
  const voices = window.speechSynthesis?.getVoices().filter((voice) =>
    voice.localService && voice.lang.toLowerCase().split("-")[0] === base);
  return voices?.find((voice) => voice.default) ?? voices?.[0];
}

export function hasLocalVoice(language: string) {
  return voiceFor(language) !== undefined;
}

export function wordSpeech(unit: Unit, language: string) {
  if (language !== "ja") return unit.text;
  if (unit.text === "\u306f" && unit.pronunciation === "wa") return "\u308f";
  if (unit.text === "\u3078" && unit.pronunciation === "e") return "\u3048";
  if (unit.text === "\u3092" && unit.pronunciation === "o") return "\u304a";
  return unit.speechReading || unit.reading?.trim() || unit.text;
}

export function sentenceSpeech(sentence: Sentence, language: string) {
  return language === "ja" ? sentence.units.map((unit) => wordSpeech(unit, language)).join("") : sentence.text;
}

export function stopLocalSpeech() {
  if (!active) return;
  active = undefined;
  window.speechSynthesis.cancel();
}

export function speakLocally(text: string, language: string, report: (error: unknown) => void) {
  const voice = voiceFor(language);
  if (!voice || !text.trim()) return false;
  stopLocalSpeech();
  const utterance = new SpeechSynthesisUtterance(text);
  active = utterance;
  utterance.lang = voice.lang;
  utterance.voice = voice;
  utterance.rate = 0.9;
  utterance.onend = () => {
    if (active === utterance) active = undefined;
  };
  utterance.onerror = (event) => {
    if (active !== utterance) return;
    active = undefined;
    report(event.error);
  };
  window.speechSynthesis.speak(utterance);
  return true;
}

export function onVoiceChange(update: () => void) {
  window.speechSynthesis?.addEventListener("voiceschanged", update);
}
