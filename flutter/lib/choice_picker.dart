// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'appearance.dart';

class PickerOption {
  const PickerOption(this.value, this.label, {this.detail});

  final String value;
  final String label;
  final String? detail;
}

typedef PickerSearch = ({String label, String noMatches, String confirm});

Future<String?> showChoicePicker(
  BuildContext context, {
  required String title,
  required List<PickerOption> options,
  required String? value,
  required String cancelLabel,
  PickerSearch? search,
}) => showDialog<String>(
  context: context,
  barrierColor: StudyPalette.of(context).scrim,
  builder: (context) => _ChoicePickerDialog(
    title: title,
    options: options,
    value: value,
    cancelLabel: cancelLabel,
    search: search,
  ),
);

class _ChoicePickerDialog extends StatefulWidget {
  const _ChoicePickerDialog({
    required this.title,
    required this.options,
    required this.value,
    required this.cancelLabel,
    required this.search,
  });

  final String title;
  final List<PickerOption> options;
  final String? value;
  final String cancelLabel;
  final PickerSearch? search;

  @override
  State<_ChoicePickerDialog> createState() => _ChoicePickerDialogState();
}

class _ChoicePickerDialogState extends State<_ChoicePickerDialog> {
  String? selection;
  String query = '';

  @override
  void initState() {
    super.initState();
    selection = widget.value;
  }

  List<PickerOption> get visibleOptions => widget.options
      .where(
        (option) => [
          option.value,
          option.label,
          option.detail ?? '',
        ].any((term) => term.toLowerCase().contains(query)),
      )
      .toList();

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final search = widget.search;
    final options = visibleOptions;
    final buttonShape = RoundedRectangleBorder(
      borderRadius: BorderRadius.circular(9),
    );
    return Dialog(
      insetPadding: const EdgeInsets.all(16),
      constraints: const BoxConstraints(maxWidth: 460),
      backgroundColor: palette.panel,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: BorderSide(color: palette.border),
      ),
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(18),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              header: true,
              child: Text(
                widget.title,
                style: const TextStyle(
                  fontSize: 18,
                  fontWeight: FontWeight.w700,
                ),
              ),
            ),
            const SizedBox(height: 14),
            if (search != null) ...[
              TextField(
                decoration: InputDecoration(
                  labelText: search.label,
                  prefixIcon: const Icon(Icons.search),
                  border: const OutlineInputBorder(),
                ),
                onChanged: (input) => setState(() {
                  query = input.trim().toLowerCase();
                  if (!visibleOptions.any(
                    (option) => option.value == selection,
                  )) {
                    selection = null;
                  }
                }),
              ),
              const SizedBox(height: 8),
            ],
            if (options.isEmpty && search != null)
              Padding(
                padding: const EdgeInsets.all(10),
                child: Semantics(
                  liveRegion: true,
                  child: Text(search.noMatches),
                ),
              ),
            for (final option in options)
              Padding(
                key: ValueKey(option.value),
                padding: const EdgeInsets.only(bottom: 5),
                child: Semantics(
                  selected: option.value == selection,
                  child: OutlinedButton(
                    autofocus: search == null && option.value == selection,
                    style: OutlinedButton.styleFrom(
                      minimumSize: const Size(0, 48),
                      visualDensity: VisualDensity.standard,
                      padding: const EdgeInsets.symmetric(
                        vertical: 8,
                        horizontal: 12,
                      ),
                      foregroundColor: option.value == selection
                          ? palette.accent
                          : palette.ink,
                      backgroundColor: option.value == selection
                          ? palette.tint
                          : palette.panel,
                      side: BorderSide(
                        color: option.value == selection
                            ? palette.tint
                            : palette.border,
                      ),
                      shape: buttonShape,
                    ),
                    onPressed: () {
                      if (search != null) {
                        setState(() => selection = option.value);
                      } else {
                        Navigator.of(context).pop(option.value);
                      }
                    },
                    child: Row(
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(option.label),
                              if (option.detail case final detail?
                                  when detail != option.label)
                                Text(
                                  detail,
                                  style: TextStyle(
                                    fontSize: 13,
                                    color: palette.quiet,
                                  ),
                                ),
                            ],
                          ),
                        ),
                        if (option.value == selection)
                          const Icon(Icons.check, size: 20),
                      ],
                    ),
                  ),
                ),
              ),
            const SizedBox(height: 7),
            Row(
              children: [
                Expanded(
                  child: OutlinedButton(
                    style: OutlinedButton.styleFrom(
                      foregroundColor: palette.ink,
                      minimumSize: const Size(0, 44),
                      visualDensity: VisualDensity.standard,
                      shape: buttonShape,
                      side: BorderSide(color: palette.border),
                    ),
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(widget.cancelLabel),
                  ),
                ),
                if (search != null) ...[
                  const SizedBox(width: 8),
                  Expanded(
                    child: FilledButton(
                      style: FilledButton.styleFrom(
                        backgroundColor: palette.action,
                        foregroundColor: StudyPalette.onAction,
                        minimumSize: const Size(0, 44),
                        visualDensity: VisualDensity.standard,
                        shape: buttonShape,
                      ),
                      onPressed: selection == null
                          ? null
                          : () => Navigator.of(context).pop(selection),
                      child: Text(search.confirm),
                    ),
                  ),
                ],
              ],
            ),
          ],
        ),
      ),
    );
  }
}
