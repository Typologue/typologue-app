import 'dart:js_interop';

import 'package:web/web.dart' as web;

import 'bridge.dart';

@JS('window.speechSynthesis')
external web.SpeechSynthesis? get _synthesis;

class LocalSpeech {
  LocalSpeech(void Function() onChanged) {
    _changed = ((web.Event _) => onChanged()).toJS;
    _synthesis?.addEventListener('voiceschanged', _changed);
  }

  late final JSFunction _changed;
  web.SpeechSynthesisUtterance? _active;

  void dispose() {
    stop();
    _synthesis?.removeEventListener('voiceschanged', _changed);
  }

  web.SpeechSynthesisVoice? _voice(String language) {
    final base = language.split('-').first;
    final voices = _synthesis?.getVoices().toDart.where(
      (voice) =>
          voice.localService &&
          voice.lang.toLowerCase().split('-').first == base,
    );
    return voices?.where((voice) => voice.default_).firstOrNull ??
        voices?.firstOrNull;
  }

  bool available(String language) => _voice(language) != null;

  void stop() {
    if (_active == null) return;
    _active = null;
    _synthesis?.cancel();
  }

  bool speak(String text, String language, void Function(Object) report) {
    final synth = _synthesis;
    final voice = _voice(language);
    if (synth == null || voice == null || text.trim().isEmpty) return false;
    stop();
    final utterance = web.SpeechSynthesisUtterance(text)
      ..lang = voice.lang
      ..voice = voice
      ..rate = 0.9;
    _active = utterance;
    utterance.onend = ((web.Event _) {
      if (identical(_active, utterance)) _active = null;
    }).toJS;
    utterance.onerror = ((web.SpeechSynthesisErrorEvent event) {
      if (!identical(_active, utterance)) return;
      _active = null;
      report(event.error);
    }).toJS;
    synth.speak(utterance);
    return true;
  }
}

String wordSpeech(Json unit, String language) {
  final text = unit['text'] as String;
  if (language != 'ja') return text;
  final pronunciation = unit['pronunciation'];
  if (text == '\u306f' && pronunciation == 'wa') return '\u308f';
  if (text == '\u3078' && pronunciation == 'e') return '\u3048';
  if (text == '\u3092' && pronunciation == 'o') return '\u304a';
  if (unit['speechReading'] case final String reading) return reading;
  final reading = (unit['reading'] as String?)?.trim();
  return reading != null && reading.isNotEmpty ? reading : text;
}

String sentenceSpeech(Json sentence, String language) {
  if (language != 'ja') return sentence['text'] as String;
  return objects(sentence['units'])
      .map((unit) => wordSpeech(unit, language))
      .join();
}
