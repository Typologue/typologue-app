// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'appearance.dart';

const defaultBindings = {
  'retrySentence': 'Tab',
  'speakSentence': 'Alt+KeyS',
  'speakWord': 'Alt+KeyW',
  'toggleTranslation': 'Alt+KeyT',
  'skipWord': 'Alt+KeyN',
};

const shortcutActions = {
  'retrySentence': 'retry_sentence',
  'speakSentence': 'read_sentence',
  'speakWord': 'read_word',
  'toggleTranslation': 'show_translation',
  'skipWord': 'skip_word',
};

final _syntax = RegExp(
  r'^(Control|Alt|Meta)\+(Shift\+)?(?:Key[A-Z]|Digit[0-9])$',
);
final _reserved = RegExp(
  r'^(?:Alt\+KeyD|(?:Control|Meta)\+Key[ABCEFHJKLMNOPQRSTUVWXYZ]|(?:Control|Meta)\+Shift\+Key[BDEIJKNPQSTWZ]|(?:Control|Meta)\+(?:Shift\+)?Digit[0-9])$',
);

bool _usable(String binding) =>
    binding == 'Tab' ||
    (_syntax.hasMatch(binding) && !_reserved.hasMatch(binding));

Map<String, String> loadBindings(Object? value) {
  final result = Map<String, String>.of(defaultBindings);
  if (value is Map) {
    for (final action in defaultBindings.keys) {
      final candidate = value[action];
      if (candidate is String && _usable(candidate)) result[action] = candidate;
    }
  }
  return result.values.toSet().length == result.length
      ? result
      : Map<String, String>.of(defaultBindings);
}

String? bindingError(
  String action,
  String binding,
  Map<String, String> bindings,
) {
  if (!_usable(binding)) return 'settings.shortcuts.reserved';
  if (bindings.entries.any(
    (entry) => entry.key != action && entry.value == binding,
  )) {
    return 'settings.shortcuts.conflict';
  }
  return null;
}

String? keyChord(KeyEvent event) {
  const modifiers = [
    LogicalKeyboardKey.altLeft,
    LogicalKeyboardKey.altRight,
    LogicalKeyboardKey.altGraph,
    LogicalKeyboardKey.controlLeft,
    LogicalKeyboardKey.controlRight,
    LogicalKeyboardKey.metaLeft,
    LogicalKeyboardKey.metaRight,
    LogicalKeyboardKey.shiftLeft,
    LogicalKeyboardKey.shiftRight,
  ];
  if (modifiers.contains(event.logicalKey)) return null;

  final usage = event.physicalKey.usbHidUsage;
  final firstLetter = PhysicalKeyboardKey.keyA.usbHidUsage;
  final firstDigit = PhysicalKeyboardKey.digit1.usbHidUsage;
  final code = switch (usage) {
    >= 0x00070004 && <= 0x0007001d =>
      'Key${String.fromCharCode(65 + usage - firstLetter)}',
    >= 0x0007001e && <= 0x00070027 => 'Digit${(usage - firstDigit + 1) % 10}',
    _ => event.logicalKey.keyLabel,
  };
  final keyboard = HardwareKeyboard.instance;
  return [
    if (keyboard.isControlPressed) 'Control',
    if (keyboard.isAltPressed) 'Alt',
    if (keyboard.isMetaPressed) 'Meta',
    if (keyboard.isShiftPressed) 'Shift',
    code,
  ].join('+');
}

String bindingLabel(String binding, String Function(String) translate) =>
    binding
        .split('+')
        .map((key) {
          if (RegExp(r'^(Key|Digit)[A-Z0-9]$').hasMatch(key))
            return key[key.length - 1];
          if (const {
            'Alt',
            'Control',
            'Meta',
            'Shift',
            'Tab',
            'Escape',
          }.contains(key)) {
            return translate('keyboard.key.${key.toLowerCase()}');
          }
          return key;
        })
        .join('+');

class ShortcutCaptureDialog extends StatefulWidget {
  const ShortcutCaptureDialog({
    super.key,
    required this.action,
    required this.bindings,
    required this.translate,
    required this.compact,
    required this.onSave,
  });

  final String action;
  final Map<String, String> Function() bindings;
  final String Function(String) translate;
  final bool compact;
  final Future<String?> Function(String binding) onSave;

  @override
  State<ShortcutCaptureDialog> createState() => _ShortcutCaptureDialogState();
}

class _ShortcutCaptureDialogState extends State<ShortcutCaptureDialog> {
  final captureFocus = FocusNode();
  String? pending;
  String? saveError;
  bool saving = false;

  @override
  void dispose() {
    captureFocus.dispose();
    super.dispose();
  }

  Future<void> save(String candidate) async {
    if (saving ||
        bindingError(widget.action, candidate, widget.bindings()) != null)
      return;
    setState(() {
      saving = true;
      saveError = null;
    });
    final failure = await widget.onSave(candidate);
    if (!mounted) return;
    if (failure == null) {
      Navigator.of(context).pop();
    } else {
      setState(() {
        saving = false;
        saveError = failure;
      });
      captureFocus.requestFocus();
    }
  }

  @override
  Widget build(BuildContext context) {
    final translate = widget.translate;
    final candidate = pending;
    final error = candidate == null
        ? null
        : bindingError(widget.action, candidate, widget.bindings());
    final fieldName = translate('settings.shortcuts.new_shortcut');
    final radius = BorderRadius.circular(9);
    final shape = RoundedRectangleBorder(borderRadius: radius);
    return PopScope(
      canPop: !saving,
      child: AlertDialog(
        alignment: widget.compact ? const Alignment(0, 0.55) : Alignment.center,
        insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 18),
        titlePadding: const EdgeInsets.fromLTRB(18, 18, 18, 10),
        contentPadding: const EdgeInsets.symmetric(horizontal: 18),
        actionsPadding: const EdgeInsets.fromLTRB(18, 18, 18, 14),
        constraints: const BoxConstraints(maxWidth: 480),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(13)),
        backgroundColor: StudyPalette.of(context).panel,
        scrollable: true,
        title: Text(
          translate('settings.shortcuts.${shortcutActions[widget.action]}'),
          style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700),
        ),
        content: Focus(
          focusNode: captureFocus,
          autofocus: true,
          onKeyEvent: (_, event) {
            if (saving || event is KeyUpEvent) return KeyEventResult.ignored;
            final chord = keyChord(event);
            if (chord == null ||
                chord == 'Escape' ||
                chord == 'Shift+Tab' ||
                (chord == 'Tab' && pending != null && event is KeyDownEvent)) {
              return KeyEventResult.ignored;
            }
            if (event is KeyDownEvent) {
              setState(() {
                pending = chord;
                saveError = null;
              });
            }
            return KeyEventResult.handled;
          },
          child: Builder(
            builder: (context) {
              final display = candidate == null
                  ? translate('settings.shortcuts.press_combination')
                  : bindingLabel(candidate, translate);
              return SizedBox(
                width: 442,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Text(
                      fieldName,
                      style: const TextStyle(fontWeight: FontWeight.w600),
                    ),
                    const SizedBox(height: 6),
                    Semantics(
                      label: fieldName,
                      value: display,
                      textField: true,
                      readOnly: true,
                      onTap: saving ? null : captureFocus.requestFocus,
                      child: GestureDetector(
                        excludeFromSemantics: true,
                        onTap: saving ? null : captureFocus.requestFocus,
                        child: InputDecorator(
                          isFocused: Focus.of(context).hasFocus,
                          decoration: InputDecoration(
                            contentPadding: const EdgeInsets.symmetric(
                              horizontal: 12,
                              vertical: 10,
                            ),
                            constraints: const BoxConstraints(minHeight: 44),
                            border: OutlineInputBorder(borderRadius: radius),
                            errorText: error == null ? null : translate(error),
                            errorMaxLines: 3,
                          ),
                          child: Text(display),
                        ),
                      ),
                    ),
                    if (saveError case final message?)
                      Semantics(
                        container: true,
                        label: translate(message),
                        liveRegion: true,
                        excludeSemantics: true,
                        child: Padding(
                          padding: const EdgeInsets.only(top: 8),
                          child: Text(
                            translate(message),
                            style: TextStyle(
                              color: Theme.of(context).colorScheme.error,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              );
            },
          ),
        ),
        actions: [
          Row(
            children: [
              Expanded(
                child: OutlinedButton(
                  onPressed: saving ? null : () => Navigator.of(context).pop(),
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    shape: shape,
                  ),
                  child: Text(translate('common.cancel')),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: FilledButton(
                  onPressed: candidate == null || error != null || saving
                      ? null
                      : () => save(candidate),
                  style: FilledButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    shape: shape,
                  ),
                  child: Text(translate('common.save')),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
