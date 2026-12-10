import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:web/web.dart' as web;

import 'bridge.dart';
import 'shortcuts.dart';

const languages = ['zh-CN', 'en', 'ja', 'ko'];
const _key = 'study-preferences-v1';

typedef DailyTarget = ({int quantity, String unit, bool preferOverTarget});

Json _optionalObject(dynamic value) => value is Map ? object(value) : {};

bool validDailyTarget(Object? value) {
  if (value is! Map) return false;
  final quantity = value['quantity'];
  final unit = value['unit'];
  return quantity is int &&
      quantity >= 1 &&
      quantity <= 10000 &&
      (unit == 'characters' || unit == 'words');
}

DailyTarget dailyTarget(String language, Json defaults, Object? overrides) {
  final byLanguage = _optionalObject(defaults['targetsByLanguage']);
  final baseline = object(byLanguage[language] ?? defaults['defaultTarget']);
  final saved = _optionalObject(overrides)[language];
  final target = validDailyTarget(saved) ? object(saved) : baseline;
  return (
    quantity: target['quantity'] as int,
    unit: target['unit'] as String,
    preferOverTarget:
        (target['preferOverTarget'] ?? baseline['preferOverTarget']) == true,
  );
}

Json dailyTargetData(DailyTarget target) => {
  'quantity': target.quantity,
  'unit': target.unit,
  'preferOverTarget': target.preferOverTarget,
};

Json _normalizeLanguageProfiles(Json data) {
  final profiles = _optionalObject(data['languageProfiles']);
  final ja = _optionalObject(profiles['ja']);
  final jaDisplay = _optionalObject(ja['display']);
  final jaTyping = _optionalObject(ja['typing']);
  final en = _optionalObject(profiles['en']);
  final enDisplay = _optionalObject(en['display']);
  bool flag(dynamic current, dynamic legacy) =>
      current is bool ? current : legacy != false;
  jaDisplay['showFurigana'] = flag(jaDisplay['showFurigana'], data['kana']);
  jaDisplay['showRomajiOnKana'] = flag(
    jaDisplay['showRomajiOnKana'],
    data['romaji'],
  );
  enDisplay['showIPA'] = flag(enDisplay['showIPA'], data['ipa']);
  jaTyping['inputMode'] = switch (jaTyping['inputMode']) {
    'direct' => 'direct',
    'japaneseIme' => 'japaneseIme',
    _ => data['japaneseInputMode'] == 'japaneseIme' ? 'japaneseIme' : 'direct',
  };
  jaTyping['lenientRomajiMatching'] = flag(
    jaTyping['lenientRomajiMatching'],
    data['lenientRomaji'],
  );
  profiles['ja'] = {...ja, 'display': jaDisplay, 'typing': jaTyping};
  profiles['en'] = {...en, 'display': enDisplay};
  return {...data, 'languageProfiles': profiles};
}

class Preferences {
  Preferences(Json data) : data = _normalizeLanguageProfiles(data) {
    _projectLegacyLanguageSettings();
  }

  factory Preferences.load() {
    final storage = web.window.localStorage;
    final track = storage.getItem('track');
    final defaults = <String, dynamic>{
      'target': track == 'en-zh-CN' ? 'en' : 'ja',
      'appearance': 'system',
      'order': track == 'ja-en' ? ['en', 'zh-CN', 'ja'] : ['zh-CN', 'en', 'ja'],
      'profiles': <String, List<String>>{},
      'dailyTargets': <String, Json>{},
      'stats': true,
      'pace': 'cpm',
      'kana': true,
      'romaji': true,
      'ipa': true,
      'summary': true,
      'hideSoftKeyboard': true,
      'japaneseInputMode': 'direct',
      'lenientRomaji': true,
      'autoSkipPunctuation': true,
      'hapticFeedback': true,
      'showStudyGrammar': true,
      'showStudyWords': true,
    };
    var migrated = false;
    try {
      final saved = storage.getItem(_key);
      if (saved != null) {
        final parsed = object(jsonDecode(saved));
        migrated = parsed['languageProfiles'] == null;
        if (parsed['order'] is! List) {
          final summaryReferences = _optionalObject(
            parsed['articleAnalysis'],
          )['translateSummaryTo'];
          final earlier = [
            parsed['nativeLanguage'],
            if (parsed['additionalNativeLanguages'] case final List extra)
              ...extra,
            if (summaryReferences case final List extra) ...extra,
          ];
          final order = earlier
              .whereType<String>()
              .map((tag) => tag == 'zh' ? 'zh-CN' : tag)
              .where(languages.contains)
              .toSet()
              .toList();
          if (order.isNotEmpty) parsed['order'] = order;
        }
        defaults.addAll(parsed);
      }
    } on FormatException catch (error) {
      debugPrint('Invalid local study preferences: $error');
    }
    defaults['shortcuts'] = loadBindings(defaults['shortcuts']);
    final preferences = Preferences(defaults);
    if (migrated) preferences.save();
    return preferences;
  }

  final Json data;

  Map<String, String> get shortcuts =>
      (data['shortcuts'] as Map).cast<String, String>();

  String get target => data['target'] as String;
  set target(String value) => data['target'] = value;
  String get appearance => switch (data['appearance']) {
    'light' => 'light',
    'dark' => 'dark',
    _ => 'system',
  };
  set appearance(String value) => data['appearance'] = value;
  String get pace => data['pace'] as String;
  List<String> get order => (data['order'] as List).cast<String>();
  Map<String, dynamic> get profiles =>
      (data['profiles'] as Map).cast<String, dynamic>();
  List<String>? slots(String target) =>
      (profiles[target] as List?)?.cast<String>();
  bool enabled(String key) => data[key] == true;

  Json _languageGroup(String language, String group) =>
      (data['languageProfiles'] as Json)[language][group] as Json;

  bool get showFurigana =>
      _languageGroup('ja', 'display')['showFurigana'] as bool;
  set showFurigana(bool value) =>
      _languageGroup('ja', 'display')['showFurigana'] = value;
  bool get showRomajiOnKana =>
      _languageGroup('ja', 'display')['showRomajiOnKana'] as bool;
  set showRomajiOnKana(bool value) =>
      _languageGroup('ja', 'display')['showRomajiOnKana'] = value;
  bool get showIPA => _languageGroup('en', 'display')['showIPA'] as bool;
  set showIPA(bool value) => _languageGroup('en', 'display')['showIPA'] = value;
  String get japaneseInputMode =>
      _languageGroup('ja', 'typing')['inputMode'] as String;
  set japaneseInputMode(String value) =>
      _languageGroup('ja', 'typing')['inputMode'] = value;
  bool get lenientRomajiMatching =>
      _languageGroup('ja', 'typing')['lenientRomajiMatching'] as bool;
  set lenientRomajiMatching(bool value) =>
      _languageGroup('ja', 'typing')['lenientRomajiMatching'] = value;

  bool showWordReading(String language) => language != 'en' || showIPA;

  Json inputProfile(String language) => {
    'mode': language == 'ja' ? japaneseInputMode : 'direct',
    'lenient': language != 'ja' || lenientRomajiMatching,
    'autoSkipPunctuation': data['autoSkipPunctuation'] != false,
  };

  List<String> references(String target, List<String> supported) =>
      (slots(target) ?? order)
          .where(
            (tag) =>
                tag != target && order.contains(tag) && supported.contains(tag),
          )
          .take(2)
          .toList();

  Preferences copy() => Preferences(object(jsonDecode(jsonEncode(data))));

  Preferences withStudySettings(Json saved) {
    final profiles = object(saved['languageProfiles']);
    final local = {...data}
      ..remove('nativeLanguage')
      ..remove('additionalNativeLanguages');
    if (local['articleAnalysis'] case final Map analysis
        when analysis.containsKey('translateSummaryTo')) {
      local['articleAnalysis'] = object(analysis)..remove('translateSummaryTo');
    }
    return Preferences({
      ...local,
      ...object(saved['shared']),
      'order': (saved['referenceLanguages'] as List).cast<String>().toList(),
      'referenceLanguages': saved['referenceLanguages'],
      'languageProfiles': profiles,
      'profiles': {
        for (final entry in profiles.entries)
          if (entry.value is Map && entry.value['referenceLanguages'] is List)
            entry.key: (entry.value['referenceLanguages'] as List)
                .cast<String>()
                .toList(),
      },
    });
  }

  void _projectLegacyLanguageSettings() {
    data.addAll({
      'kana': showFurigana,
      'romaji': showRomajiOnKana,
      'ipa': showIPA,
      'japaneseInputMode': japaneseInputMode,
      'lenientRomaji': lenientRomajiMatching,
    });
  }

  void save() {
    _projectLegacyLanguageSettings();
    web.window.localStorage.setItem(_key, jsonEncode(data));
  }
}
