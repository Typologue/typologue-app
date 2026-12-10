import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'bridge.dart';

@JS('typologueInputPreview')
external JSObject? get _matcher;

@JS('typologueInputPreview.project')
external JSAny? _project(
  JSAny? checkpoint,
  JSArray<JSString> keys,
  JSString target,
  JSString mode,
  JSAny? sentences,
  JSAny? inputKeys,
  JSAny? romajiRules,
);

@JS('typologueInputPreview.collect')
external JSAny? _collect(
  JSAny? checkpoint,
  JSArray<JSString> keys,
  JSString target,
  JSString mode,
  JSAny? sentences,
  JSAny? inputKeys,
  JSAny? romajiRules,
);

@JS('typologueInputPreview.hint')
external JSString? _hint(
  JSAny? unit,
  JSArray<JSString> keys,
  JSString typed,
  JSAny? romajiRules,
);

typedef TypingVisualCursor = ({
  int sentence,
  int unit,
  String typed,
  bool complete,
  bool rejected,
});

typedef TypingCollection = ({int consumed, Json? batch});

TypingVisualCursor visualCursor(Json checkpoint, {bool rejected = false}) => (
  sentence: checkpoint['sentence'] as int,
  unit: checkpoint['unit'] as int,
  typed: checkpoint['typed'] as String,
  complete: checkpoint['complete'] == true,
  rejected: rejected,
);

class TypingPreviewPlan {
  TypingPreviewPlan(Json lesson, List? inputKeys, Json? romajiRules)
    : target = (lesson['target'] as String).toJS,
      sentences = [
        for (final sentence in objects(lesson['sentences']))
          {
            'units': [
              for (final unit in objects(sentence['units']))
                {
                  'text': unit['text'],
                  if (unit['reading'] != null) 'reading': unit['reading'],
                  'keys': unit['keys'],
                },
            ],
          },
      ].jsify(),
      inputKeys = inputKeys.jsify(),
      romajiRules = romajiRules.jsify();

  final JSString target;
  final JSAny? sentences;
  final JSAny? inputKeys;
  final JSAny? romajiRules;
  bool available = true;
  late final bool canCollect =
      _matcher?.getProperty<JSAny?>('collect'.toJS)?.isA<JSFunction>() == true;
  late final bool canHint =
      _matcher?.getProperty<JSAny?>('hint'.toJS)?.isA<JSFunction>() == true;

  JSAny? _cursor(Json checkpoint) => {
    'sentence': checkpoint['sentence'],
    'unit': checkpoint['unit'],
    'typed': checkpoint['typed'],
    'complete': checkpoint['complete'],
  }.jsify();

  JSString _mode(Json checkpoint) =>
      (checkpoint['inputProfile']?['mode'] as String? ?? 'direct').toJS;

  String? hint(Json unit, List<String> keys, String typed) {
    if (!available || !canHint || keys.isEmpty) return null;
    try {
      return _hint(
        {
          'text': unit['text'],
          if (unit['reading'] != null) 'reading': unit['reading'],
        }.jsify(),
        keys.map((key) => key.toJS).toList().toJS,
        typed.toJS,
        romajiRules,
      )?.toDart;
    } catch (_) {
      return null;
    }
  }

  TypingVisualCursor? project(Json checkpoint, Iterable<String> pending) {
    if (!available || pending.isEmpty) return null;
    try {
      final preview = object(
        _project(
          _cursor(checkpoint),
          pending.map((key) => key.toJS).toList().toJS,
          target,
          _mode(checkpoint),
          sentences,
          inputKeys,
          romajiRules,
        ).dartify(),
      );
      return visualCursor(preview, rejected: preview['rejected'] == true);
    } catch (_) {
      available = false;
      return null;
    }
  }

  TypingCollection? collect(Json checkpoint, List<String> pending) {
    if (!canCollect || pending.isEmpty) return null;
    final result = object(
      _collect(
        _cursor(checkpoint),
        pending.map((key) => key.toJS).toList().toJS,
        target,
        _mode(checkpoint),
        sentences,
        inputKeys,
        romajiRules,
      ).dartify(),
    );
    final consumed = result['consumed'] as int;
    return (
      consumed: consumed,
      batch: result['batch'] == null ? null : object(result['batch']),
    );
  }
}
