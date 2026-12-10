import 'dart:async';
import 'dart:ui' show SemanticsValidationResult;

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'bridge.dart';
import 'language_picker.dart';
import 'preferences.dart';

typedef Translate = String Function(String key, [Map<String, Object> values]);

String estimateText(Translate t, Json estimate) {
  final min = estimate['minMinutes'] as int;
  final max = estimate['maxMinutes'] as int;
  return min == max
      ? t('settings.daily.estimated_minutes', {'minutes': min})
      : t('settings.daily.estimated_minute_range', {'min': min, 'max': max});
}

String studyAmount(Translate t, String unit, int quantity) => t(
  'settings.daily.${unit == 'words' ? 'word' : 'character'}_amount',
  {'count': quantity},
);

class DailyStudyEditor extends StatefulWidget {
  const DailyStudyEditor({
    super.key,
    required this.t,
    required this.header,
    required this.compact,
    required this.scrollController,
    required this.languageName,
    required this.languages,
    required this.initialLanguage,
    required this.getTarget,
    required this.saving,
    required this.estimate,
    required this.onCancel,
    required this.onSave,
  });

  final Translate t;
  final Widget header;
  final bool compact;
  final ScrollController scrollController;
  final String Function(String) languageName;
  final List<String> languages;
  final String initialLanguage;
  final DailyTarget Function(String) getTarget;
  final bool saving;
  final Future<Json> Function(String, DailyTarget) estimate;
  final VoidCallback onCancel;
  final Future<bool> Function(String, DailyTarget) onSave;

  @override
  State<DailyStudyEditor> createState() => _DailyStudyEditorState();
}

class _DailyStudyEditorState extends State<DailyStudyEditor> {
  final quantityField = TextEditingController();
  final saveFocus = FocusNode();
  static final wholeNumber = RegExp(r'^\d+$');
  final drafts =
      <
        String,
        ({DailyTarget target, String quantity, bool valid, int sliderLimit})
      >{};
  late String language;
  late DailyTarget target;
  late int sliderLimit;
  bool valid = true;
  Json? forecast;
  bool estimateFailed = false;
  Timer? timer;
  int generation = 0;

  @override
  void initState() {
    super.initState();
    loadTarget(widget.initialLanguage);
  }

  @override
  void dispose() {
    timer?.cancel();
    quantityField.dispose();
    saveFocus.dispose();
    super.dispose();
  }

  void loadTarget(String selected) {
    language = selected;
    final draft = drafts[selected];
    target = draft?.target ?? widget.getTarget(language);
    sliderLimit =
        draft?.sliderLimit ??
        target.quantity.clamp(target.unit == 'words' ? 200 : 400, 10000);
    quantityField.text = draft?.quantity ?? '${target.quantity}';
    valid = draft?.valid ?? true;
    requestEstimate();
  }

  void requestEstimate() {
    timer?.cancel();
    final request = ++generation;
    forecast = null;
    estimateFailed = false;
    if (!valid) return;
    final selected = language;
    final requested = target;
    timer = Timer(const Duration(milliseconds: 100), () async {
      try {
        final result = await widget.estimate(selected, requested);
        if (mounted && request == generation) {
          setState(() {
            forecast = result;
            estimateFailed = false;
          });
        }
      } catch (failure) {
        debugPrint(failure.toString());
        if (mounted && request == generation) {
          setState(() => estimateFailed = true);
        }
      }
    });
  }

  void updateQuantity(int? quantity) {
    setState(() {
      valid = quantity != null && quantity >= 1 && quantity <= 10000;
      if (valid) {
        target = (
          quantity: quantity!,
          unit: target.unit,
          preferOverTarget: target.preferOverTarget,
        );
        if (quantity > sliderLimit) sliderLimit = quantity;
      }
      requestEstimate();
    });
  }

  Future<void> saveTarget() async {
    if (await widget.onSave(language, target) || !mounted) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) saveFocus.requestFocus();
    });
  }

  Widget settingsRow(
    String name,
    Widget control, {
    bool labelInControl = false,
  }) => Row(
    children: [
      Expanded(
        child: ExcludeSemantics(
          excluding: labelInControl,
          child: Text(
            name,
            style: const TextStyle(fontWeight: FontWeight.w600),
          ),
        ),
      ),
      const SizedBox(width: 8),
      control,
    ],
  );

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final scheme = Theme.of(context).colorScheme;
    final color = scheme.primary;
    final suffix = target.unit == 'words' ? 'word' : 'character';
    final direction = target.preferOverTarget
        ? 'slightly_above'
        : 'slightly_below';
    final controls = Card(
      margin: EdgeInsets.zero,
      elevation: 0,
      color: scheme.surface,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: scheme.outlineVariant),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            settingsRow(
              t('language.learning_language'),
              LanguagePickerField(
                t: t,
                languageName: widget.languageName,
                value: language,
                choices: widget.languages,
                showLabel: false,
                onChanged: widget.saving
                    ? null
                    : (selected) => setState(() {
                        drafts[language] = (
                          target: target,
                          quantity: quantityField.text,
                          valid: valid,
                          sliderLimit: sliderLimit,
                        );
                        loadTarget(selected);
                      }),
              ),
              labelInControl: true,
            ),
            const SizedBox(height: 6),
            settingsRow(
              t('settings.daily.unit'),
              Semantics(
                label: t('settings.daily.unit'),
                child: SegmentedButton<String>(
                  showSelectedIcon: false,
                  segments: [
                    for (final unit in ['characters', 'words'])
                      ButtonSegment(
                        value: unit,
                        label: Text(t('settings.daily.$unit')),
                      ),
                  ],
                  selected: {target.unit},
                  onSelectionChanged: widget.saving
                      ? null
                      : (selected) => setState(() {
                          final unit = selected.single;
                          target = (
                            quantity: target.quantity,
                            unit: unit,
                            preferOverTarget: target.preferOverTarget,
                          );
                          sliderLimit = target.quantity.clamp(
                            unit == 'words' ? 200 : 400,
                            10000,
                          );
                          requestEstimate();
                        }),
                ),
              ),
            ),
            const Divider(),
            settingsRow(
              t('settings.daily.target'),
              SizedBox(
                width: 124,
                child: Semantics(
                  container: true,
                  label: t('settings.daily.target'),
                  textField: true,
                  validationResult: valid
                      ? SemanticsValidationResult.none
                      : SemanticsValidationResult.invalid,
                  identifier: 'daily-study-quantity',
                  child: TextField(
                    controller: quantityField,
                    enabled: !widget.saving,
                    decoration: InputDecoration(
                      suffixText: t('settings.daily.${suffix}_suffix'),
                      border: const OutlineInputBorder(),
                      isDense: true,
                      contentPadding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 11,
                      ),
                    ),
                    keyboardType: TextInputType.number,
                    onChanged: (value) => updateQuantity(
                      wholeNumber.hasMatch(value)
                          ? int.tryParse(value, radix: 10)
                          : null,
                    ),
                  ),
                ),
              ),
              labelInControl: true,
            ),
            if (!valid)
              Semantics(
                container: true,
                liveRegion: true,
                child: Text(
                  t('settings.daily.invalid_target'),
                  style: TextStyle(color: scheme.error),
                ),
              ),
            Semantics(
              container: true,
              label: t('settings.daily.target'),
              child: Slider(
                min: 1,
                max: sliderLimit.toDouble(),
                divisions: sliderLimit - 1,
                value: target.quantity.toDouble(),
                semanticFormatterCallback: (value) =>
                    studyAmount(t, target.unit, value.round()),
                onChanged: widget.saving
                    ? null
                    : (value) {
                        quantityField.text = '${value.round()}';
                        updateQuantity(value.round());
                      },
              ),
            ),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [const Text('1'), Text('$sliderLimit')],
            ),
            const Divider(),
            settingsRow(
              t('settings.daily.prefer_over_target'),
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(t('settings.daily.$direction')),
                  const SizedBox(width: 8),
                  Semantics(
                    container: true,
                    label: t('settings.daily.prefer_over_target'),
                    child: Switch.adaptive(
                      value: target.preferOverTarget,
                      onChanged: widget.saving
                          ? null
                          : (value) => setState(() {
                              target = (
                                quantity: target.quantity,
                                unit: target.unit,
                                preferOverTarget: value,
                              );
                            }),
                    ),
                  ),
                ],
              ),
            ),
            const Divider(),
            Wrap(
              spacing: 12,
              runSpacing: 6,
              alignment: WrapAlignment.spaceBetween,
              children: [
                Text(
                  t(
                    forecast?['personalized'] == true
                        ? 'settings.daily.personalized_time'
                        : 'settings.daily.estimated_time',
                  ),
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
                Semantics(
                  container: true,
                  liveRegion: true,
                  child: Text(
                    estimateFailed
                        ? t('settings.daily.estimate_unavailable')
                        : forecast == null
                        ? ''
                        : estimateText(t, forecast!),
                    style: TextStyle(
                      color: color,
                      fontSize: 17,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
    final cancel = OutlinedButton(
      style: OutlinedButton.styleFrom(
        minimumSize: const Size(96, 44),
        visualDensity: VisualDensity.standard,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
      ),
      onPressed: widget.saving ? null : widget.onCancel,
      child: Text(t('common.cancel')),
    );
    final save = FilledButton(
      style: FilledButton.styleFrom(
        minimumSize: const Size(96, 44),
        visualDensity: VisualDensity.standard,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
      ),
      focusNode: saveFocus,
      onPressed: valid && !widget.saving ? saveTarget : null,
      child: Text(t('common.save')),
    );
    final actions = Padding(
      padding: const EdgeInsets.only(top: 20),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.end,
        children: [
          if (widget.compact) Expanded(flex: 6, child: cancel) else cancel,
          const SizedBox(width: 12),
          if (widget.compact) Expanded(flex: 7, child: save) else save,
        ],
      ),
    );
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 540),
        child: CustomScrollView(
          controller: widget.scrollController,
          slivers: [
            SliverToBoxAdapter(child: widget.header),
            SliverToBoxAdapter(child: controls),
            if (widget.compact)
              SliverFillRemaining(
                hasScrollBody: false,
                child: Align(alignment: Alignment.bottomCenter, child: actions),
              )
            else
              SliverToBoxAdapter(child: actions),
          ],
        ),
      ),
    );
  }
}
