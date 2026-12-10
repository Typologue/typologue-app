import 'dart:async';

import 'package:flutter/material.dart'; // ignore: deprecated_member_use
import 'package:flutter/services.dart';

import 'appearance.dart';
import 'bridge.dart';
import 'reading.dart' show dialogueSpeaker;

class MistakeDrill extends StatefulWidget {
  const MistakeDrill({
    required this.engine,
    required this.request,
    required this.language,
    required this.keyboardEntry,
    required this.t,
    required this.onBack,
    super.key,
  });

  final Engine engine;
  final Json request;
  final String language;
  final bool keyboardEntry;
  final String Function(String, [Map<String, Object>]) t;
  final VoidCallback onBack;

  @override
  State<MistakeDrill> createState() => _MistakeDrillState();
}

class _MistakeDrillState extends State<MistakeDrill> {
  final input = TextEditingController();
  final backFocus = FocusNode(debugLabel: 'mistake drill back');
  final inputFocus = FocusNode(debugLabel: 'mistake word input');
  final nextFocus = FocusNode(debugLabel: 'next mistake word');
  final sourceFocus = <int, FocusNode>{};
  List<Json> words = [];
  int index = 0;
  int correct = 0;
  Json? answer;
  bool hint = false;
  bool loaded = false;
  bool busy = false;
  bool failed = false;
  bool openingSource = false;

  Json? get word => words.elementAtOrNull(index);
  bool get completed => loaded && words.isNotEmpty && word == null;
  bool get usingIme => word?['inputProfile']?['mode'] == 'japaneseIme';

  @override
  void initState() {
    super.initState();
    if (widget.keyboardEntry) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && backFocus.context?.mounted == true) {
          backFocus.requestFocus();
        }
      });
    }
    unawaited(load(focusAnswer: !widget.keyboardEntry));
  }

  @override
  void dispose() {
    input.dispose();
    backFocus.dispose();
    inputFocus.dispose();
    nextFocus.dispose();
    for (final node in sourceFocus.values) {
      node.dispose();
    }
    super.dispose();
  }

  void resetWord() {
    input.clear();
    answer = null;
    hint = false;
    failed = false;
  }

  void restoreFocus() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || openingSource) return;
      if (answer?['correct'] == true || completed) {
        nextFocus.requestFocus();
      } else if (word != null && !usingIme) {
        inputFocus.requestFocus();
      }
    });
  }

  Future<void> load({bool focusAnswer = true}) async {
    setState(() {
      resetWord();
      busy = true;
    });
    try {
      final generated = objects(
        await widget.engine.call('generateMistakeDrill', widget.request),
      );
      if (!mounted) return;
      setState(() {
        words = generated;
        index = correct = 0;
        loaded = true;
      });
    } catch (error) {
      debugPrint(error.toString());
      if (mounted) setState(() => failed = true);
    } finally {
      if (mounted) {
        setState(() => busy = false);
        if (focusAnswer) restoreFocus();
      }
    }
  }

  Future<void> check() async {
    final current = word;
    final composition = input.value.composing;
    if (busy ||
        current == null ||
        answer?['correct'] == true ||
        input.text.trim().isEmpty ||
        (composition.isValid && !composition.isCollapsed)) {
      return;
    }
    final source = object((current['sources'] as List).first);
    setState(() {
      busy = true;
      failed = false;
    });
    try {
      final result = object(
        await widget.engine.call('checkMistakeWord', {
          'selection': source['selection'],
          'sentence': source['sentence'],
          'unit': source['unit'],
          'inputProfile': current['inputProfile'],
          'input': input.text,
        }),
      );
      if (!mounted) return;
      setState(() {
        answer = result;
        if (result['correct'] == true) correct++;
      });
    } catch (error) {
      debugPrint(error.toString());
      if (mounted) setState(() => failed = true);
    } finally {
      if (mounted) {
        setState(() => busy = false);
        restoreFocus();
      }
    }
  }

  void advance() {
    setState(() {
      index++;
      resetWord();
    });
    restoreFocus();
  }

  Future<void> openSource(Json source, int index) async {
    if (openingSource) return;
    final opener = sourceFocus[index]!;
    final highlighted = GlobalKey();
    var positioned = false;
    openingSource = true;
    final contextResult = widget.engine
        .call('getMistakeSource', {
          'selection': source['selection'],
          'sentence': source['sentence'],
          'unit': source['unit'],
        })
        .then(
          (result) =>
              (lines: result == null ? null : objects(result), failed: false),
          onError: (Object failure) {
            debugPrint(failure.toString());
            return (lines: null, failed: true);
          },
        );
    try {
      await showDialog<void>(
        context: context,
        builder: (context) {
          final palette = StudyPalette.of(context);
          return AlertDialog(
            title: Semantics(
              header: true,
              identifier: 'mistake-source-title',
              child: Text(
                source['title'] as String,
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
              ),
            ),
            content: SizedBox(
              width: 520,
              child: FutureBuilder(
                future: contextResult,
                builder: (context, snapshot) {
                  final result = snapshot.data;
                  final lines = result?.lines;
                  if (lines != null && !positioned) {
                    positioned = true;
                    WidgetsBinding.instance.addPostFrameCallback((_) {
                      final anchor = highlighted.currentContext;
                      if (anchor != null)
                        Scrollable.ensureVisible(anchor, alignment: .25);
                    });
                  }
                  return ConstrainedBox(
                    constraints: BoxConstraints(
                      maxHeight: MediaQuery.sizeOf(context).height * .55,
                    ),
                    child: SingleChildScrollView(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          if (result == null)
                            Semantics(
                              liveRegion: true,
                              child: Text(widget.t('draft.loading')),
                            )
                          else if (lines == null) ...[
                            Semantics(
                              liveRegion: true,
                              child: Text(
                                widget.t(
                                  result.failed
                                      ? 'draft.error'
                                      : 'favorites.source_unavailable',
                                ),
                              ),
                            ),
                            Text(source['excerpt'] as String),
                          ] else
                            for (final (index, line) in lines.indexed)
                              Container(
                                key: line['highlighted'] == true
                                    ? highlighted
                                    : null,
                                padding: const EdgeInsets.all(8),
                                color: line['highlighted'] == true
                                    ? palette.tint
                                    : null,
                                child: Semantics(
                                  selected: line['highlighted'] == true,
                                  child: Column(
                                    crossAxisAlignment: CrossAxisAlignment.start,
                                    children: [
                                      ?dialogueSpeaker(
                                        line['speaker'],
                                        index == 0 || line['highlighted'] == true
                                            ? null
                                            : lines[index - 1]['speaker'],
                                      ),
                                      Text(line['text'] as String),
                                    ],
                                  ),
                                ),
                              ),
                        ],
                      ),
                    ),
                  );
                },
              ),
            ),
            actions: [
              MergeSemantics(
                child: Semantics(
                  identifier: 'mistake-source-back',
                  child: TextButton(
                    autofocus: true,
                    style: TextButton.styleFrom(
                      minimumSize: const Size(48, 48),
                      visualDensity: VisualDensity.standard,
                    ),
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(widget.t('common.back')),
                  ),
                ),
              ),
            ],
          );
        },
      );
    } finally {
      openingSource = false;
      if (mounted && opener.context?.mounted == true) {
        opener.requestFocus();
      }
    }
  }

  KeyEventResult koreanKey(FocusNode node, KeyEvent event) {
    final keyboard = HardwareKeyboard.instance;
    final usage = event.physicalKey.usbHidUsage;
    if (widget.language != 'ko' ||
        busy ||
        answer?['correct'] == true ||
        keyboard.isControlPressed ||
        keyboard.isAltPressed ||
        keyboard.isMetaPressed ||
        (event is! KeyDownEvent && event is! KeyRepeatEvent) ||
        usage < 0x00070004 ||
        usage > 0x0007001d) {
      return KeyEventResult.ignored;
    }
    final character = String.fromCharCode(
      (keyboard.isShiftPressed ? 65 : 97) + usage - 0x00070004,
    );
    if (event.character == character || !input.selection.isValid) {
      return KeyEventResult.ignored;
    }
    final selection = input.selection;
    final text = input.text.replaceRange(
      selection.start,
      selection.end,
      character,
    );
    if (text.length <= 512) {
      setState(
        () => input.value = TextEditingValue(
          text: text,
          selection: TextSelection.collapsed(offset: selection.start + 1),
        ),
      );
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final current = word;
    final t = widget.t;
    final matched = answer?['correct'] == true;
    final drill = ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 690),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              MergeSemantics(
                child: Semantics(
                  identifier: 'mistake-drill-back',
                  child: IconButton(
                    focusNode: backFocus,
                    tooltip: t('common.back'),
                    color: palette.accent,
                    onPressed: widget.onBack,
                    icon: const Icon(Icons.arrow_back),
                    constraints: const BoxConstraints.tightFor(
                      width: 48,
                      height: 48,
                    ),
                  ),
                ),
              ),
              Expanded(
                child: Text(
                  t('mistakes.title'),
                  style: Theme.of(context).textTheme.headlineSmall,
                ),
              ),
            ],
          ),
          const SizedBox(height: 12),
          if (failed)
            Text(t('draft.error'), style: TextStyle(color: palette.error)),
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  if (current != null) ...[
                    Text(
                      t('mistakes.progress', {
                        'count': index + 1,
                        'total': words.length,
                      }),
                      style: TextStyle(color: palette.quiet),
                    ),
                    const SizedBox(height: 8),
                    Wrap(
                      spacing: 8,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(
                          current['word'] as String,
                          style: Theme.of(context).textTheme.headlineSmall,
                        ),
                        if (current['reading'] case final String reading
                            when reading != current['word'])
                          Text(reading, style: TextStyle(color: palette.quiet)),
                      ],
                    ),
                    const SizedBox(height: 16),
                    Focus(
                      onKeyEvent: koreanKey,
                      child: TextField(
                        controller: input,
                        focusNode: inputFocus,
                        maxLength: 512,
                        readOnly: busy || matched,
                        autocorrect: false,
                        enableSuggestions: false,
                        decoration: InputDecoration(
                          labelText: t(
                            usingIme
                                ? 'mistakes.ime_answer'
                                : 'mistakes.answer',
                          ),
                          border: const OutlineInputBorder(),
                          counterText: '',
                        ),
                        onChanged: (_) => setState(() {}),
                        onSubmitted: (_) => unawaited(check()),
                      ),
                    ),
                    if (answer != null)
                      Padding(
                        padding: const EdgeInsets.only(top: 8),
                        child: Semantics(
                          liveRegion: true,
                          child: Text(
                            t(
                              matched
                                  ? 'mistakes.correct'
                                  : 'mistakes.try_again',
                            ),
                            style: TextStyle(
                              color: matched ? palette.success : palette.error,
                            ),
                          ),
                        ),
                      ),
                    if (hint) ...[
                      const SizedBox(height: 6),
                      Text(
                        (answer!['expected'] as List).join(' / '),
                        style: TextStyle(color: palette.accent),
                      ),
                    ],
                    const SizedBox(height: 12),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        if (matched)
                          FilledButton(
                            focusNode: nextFocus,
                            onPressed: advance,
                            child: Text(t('mistakes.next')),
                          )
                        else ...[
                          FilledButton(
                            onPressed: busy || input.text.trim().isEmpty
                                ? null
                                : check,
                            child: Text(t('mistakes.check')),
                          ),
                          OutlinedButton(
                            onPressed: busy ? null : advance,
                            child: Text(t('mistakes.skip')),
                          ),
                          if (answer != null && !hint)
                            OutlinedButton(
                              onPressed: () => setState(() => hint = true),
                              child: Text(t('mistakes.show_input')),
                            ),
                        ],
                      ],
                    ),
                  ] else ...[
                    if (!failed)
                      Semantics(
                        liveRegion: true,
                        child: Text(
                          completed
                              ? t('mistakes.result', {
                                  'count': correct,
                                  'total': words.length,
                                })
                              : t(loaded ? 'mistakes.empty' : 'draft.loading'),
                        ),
                      ),
                    if (completed || failed) ...[
                      const SizedBox(height: 10),
                      OutlinedButton(
                        focusNode: nextFocus,
                        onPressed: busy ? null : load,
                        child: Text(t('draft.restart')),
                      ),
                    ],
                  ],
                ],
              ),
            ),
          ),
          if (current != null) ...[
            const SizedBox(height: 16),
            Text(
              t('review.source_articles'),
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 6),
            for (final (sourceIndex, source) in objects(
              current['sources'],
            ).indexed)
              Card(
                child: ListTile(
                  focusNode: sourceFocus.putIfAbsent(
                    sourceIndex,
                    FocusNode.new,
                  ),
                  title: Text(source['title'] as String),
                  subtitle: Text(source['excerpt'] as String),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () => unawaited(openSource(source, sourceIndex)),
                ),
              ),
          ],
        ],
      ),
    );
    return Focus(
      skipTraversal: true,
      includeSemantics: false,
      onKeyEvent: (_, event) {
        if (event is! KeyDownEvent ||
            event.logicalKey != LogicalKeyboardKey.escape ||
            openingSource ||
            !input.value.composing.isCollapsed) {
          return KeyEventResult.ignored;
        }
        widget.onBack();
        return KeyEventResult.handled;
      },
      child: FocusTraversalGroup(
        policy: WidgetOrderTraversalPolicy(),
        child: drill,
      ),
    );
  }
}
