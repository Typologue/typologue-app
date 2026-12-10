// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'appearance.dart';
import 'choice_picker.dart';

class LanguagePickerField extends StatelessWidget {
  const LanguagePickerField({
    super.key,
    required this.t,
    required this.languageName,
    required this.choices,
    required this.onChanged,
    this.value = '',
    this.label = 'language.learning_language',
    this.pickerTitle,
    this.focusNode,
    this.allowEmpty = false,
    this.adding = false,
    this.showLabel = true,
    this.highlighted = false,
    this.expanded = false,
  });

  final String Function(String) t;
  final String Function(String) languageName;
  final List<String> choices;
  final ValueChanged<String>? onChanged;
  final String value;
  final String label;
  final String? pickerTitle;
  final FocusNode? focusNode;
  final bool allowEmpty;
  final bool adding;
  final bool showLabel;
  final bool highlighted;
  final bool expanded;

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final name = value.isNotEmpty
        ? languageName(value)
        : t(allowEmpty ? 'settings.reference.none' : label);
    final accent = highlighted || adding;
    final trigger = OutlinedButton(
      focusNode: focusNode,
      style: OutlinedButton.styleFrom(
        minimumSize: const Size(0, 44),
        visualDensity: VisualDensity.standard,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        foregroundColor: accent ? palette.accent : palette.ink,
        backgroundColor: accent ? palette.tint : palette.panel,
        side: BorderSide(color: accent ? palette.tint : palette.border),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(accent ? 24 : 9),
        ),
      ),
      onPressed: onChanged == null || (choices.isEmpty && !allowEmpty)
          ? null
          : () async {
              final keyboard =
                  FocusManager.instance.highlightMode ==
                  FocusHighlightMode.traditional;
              final selected = await showChoicePicker(
                context,
                title: t(
                  pickerTitle ??
                      (adding
                          ? 'settings.reference.add_reference'
                          : allowEmpty
                          ? 'settings.reference.choose'
                          : 'language.choose_learning_language'),
                ),
                options: [
                  for (final tag in choices)
                    PickerOption(
                      tag,
                      languageName(tag),
                      detail: adding
                          ? t('language.native.${tag == 'zh-CN' ? 'zh' : tag}')
                          : null,
                    ),
                  if (allowEmpty)
                    PickerOption('', t('settings.reference.none')),
                ],
                value: adding ? null : value,
                cancelLabel: t('common.cancel'),
                search: adding
                    ? (
                        label: t('language.search'),
                        noMatches: t('language.no_matches'),
                        confirm: t('common.add'),
                      )
                    : null,
              );
              if (!context.mounted) return;
              if (keyboard) focusNode?.requestFocus();
              if (selected != null && (adding || selected != value)) {
                onChanged!(selected);
              }
            },
      child: Semantics(
        label: adding ? name : '${t(label)}, $name',
        excludeSemantics: true,
        child: Row(
          mainAxisSize: expanded ? MainAxisSize.max : MainAxisSize.min,
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            Flexible(child: Text(name)),
            if (!adding) ...[
              const SizedBox(width: 6),
              const Icon(Icons.keyboard_arrow_down, size: 18),
            ],
          ],
        ),
      ),
    );
    if (!showLabel || adding) return trigger;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: expanded
          ? CrossAxisAlignment.stretch
          : CrossAxisAlignment.start,
      children: [
        ExcludeSemantics(
          child: Text(
            t(label),
            style: TextStyle(fontSize: 14, color: palette.quiet),
          ),
        ),
        const SizedBox(height: 5),
        trigger,
      ],
    );
  }
}
