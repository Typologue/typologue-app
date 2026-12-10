import 'dart:async';
import 'dart:math';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'bridge.dart';
import 'appearance.dart';
import 'daily_study.dart' show Translate;

class CacheCleanupDialog extends StatefulWidget {
  const CacheCleanupDialog({
    super.key,
    required this.engine,
    required this.t,
    required this.title,
    required this.tier,
    required this.size,
    this.articleId,
  });

  final Engine engine;
  final Translate t;
  final String title;
  final String tier;
  final String Function(int) size;
  final String? articleId;

  @override
  State<CacheCleanupDialog> createState() => _CacheCleanupDialogState();
}

class _CacheCleanupDialogState extends State<CacheCleanupDialog> {
  Json? estimate;
  bool busy = false;
  String? error;
  final random = Random.secure();
  late String mutation = mutationId();

  Json get scope => {'tier': widget.tier, 'articleId': ?widget.articleId};
  String mutationId() => List.generate(
    4,
    (_) => random.nextInt(0x100000000).toRadixString(16).padLeft(8, '0'),
  ).join();

  @override
  void initState() {
    super.initState();
    unawaited(refresh());
  }

  Future<void> refresh() async {
    try {
      final latest = object(
        await widget.engine.call('estimateAnalysisCleanup', scope),
      );
      if (mounted) setState(() => estimate = latest);
    } catch (failure) {
      debugPrint('$failure');
      if (mounted) setState(() => error = 'storage.cache.cleanup_failed');
    }
  }

  Future<void> commit() async {
    final current = estimate;
    if (current == null || busy) return;
    setState(() {
      busy = true;
      error = null;
    });
    try {
      await widget.engine.call('trimArticleAnalysis', {
        ...scope,
        'expectedGeneration': current['generation'],
        'mutationId': mutation,
      });
      if (mounted) Navigator.of(context).pop(true);
    } catch (failure) {
      debugPrint('$failure');
      if (!mounted) return;
      setState(() {
        estimate = null;
        error = 'storage.cache.cleanup_failed';
      });
      await refresh();
      if (!mounted) return;
      setState(() {
        if (estimate != null &&
            estimate!['generation'] != current['generation']) {
          mutation = mutationId();
          error = 'storage.cache.cleanup_changed';
        }
        busy = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final clear = widget.tier == 'clear';
    final bytes = estimate?['bytes'] as int?;
    return PopScope(
      canPop: !busy,
      child: AlertDialog(
        constraints: const BoxConstraints(maxWidth: 480),
        insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
        scrollable: true,
        title: Text(
          t(clear ? 'storage.cache.clear_analysis' : 'storage.cache.trim'),
        ),
        content: SizedBox(
          width: 442,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                widget.title,
                style: const TextStyle(fontWeight: FontWeight.w700),
              ),
              const SizedBox(height: 8),
              Text(
                t(
                  clear
                      ? 'storage.cache.clear_description'
                      : 'storage.cache.trim_description',
                ),
              ),
              const SizedBox(height: 12),
              if (bytes != null)
                Wrap(
                  spacing: 12,
                  children: [
                    Text(t('storage.cache.estimated_reclaimed')),
                    Text(widget.size(bytes)),
                  ],
                )
              else if (error == null)
                Text(t('draft.loading')),
              if (error case final message?)
                Semantics(
                  liveRegion: true,
                  child: Text(
                    t(message),
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
            ],
          ),
        ),
        actions: [
          OutlinedButton(
            autofocus: true,
            onPressed: busy ? null : () => Navigator.of(context).pop(false),
            child: Text(t('common.cancel')),
          ),
          FilledButton(
            onPressed: busy || bytes == null ? null : commit,
            style: clear
                ? FilledButton.styleFrom(
                    backgroundColor: StudyPalette.of(context).errorAction,
                    foregroundColor: StudyPalette.onAction,
                  )
                : null,
            child: Text(
              t(clear ? 'common.clear' : 'storage.cache.trim_action'),
            ),
          ),
        ],
      ),
    );
  }
}

class CacheRebuildPanel extends StatefulWidget {
  const CacheRebuildPanel({
    super.key,
    required this.engine,
    required this.t,
    required this.title,
    required this.articleId,
    required this.references,
    required this.onClose,
  });

  final Engine engine;
  final Translate t;
  final String title;
  final String articleId;
  final List<String> Function(String) references;
  final VoidCallback onClose;

  @override
  State<CacheRebuildPanel> createState() => _CacheRebuildPanelState();
}

class _CacheRebuildPanelState extends State<CacheRebuildPanel> {
  List<Json>? targets;
  Json? progress;
  Timer? timer;
  int selected = 0;
  int overviewTotal = 1;
  bool busy = false;
  String? error;

  @override
  void initState() {
    super.initState();
    unawaited(loadTargets());
  }

  Future<void> loadTargets() async {
    try {
      final result = objects(
        await widget.engine.call('listAnalysisRebuildTargets', {
          'articleId': widget.articleId,
        }),
      );
      if (mounted) setState(() => targets = result);
    } catch (failure) {
      debugPrint('$failure');
      if (mounted) setState(() => error = 'storage.cache.rebuild_failed');
    }
  }

  Future<bool> cancel(int? taskId) async {
    if (taskId == null) return true;
    try {
      await widget.engine.call('cancelAnalysisRebuild', {'taskId': taskId});
      return true;
    } catch (failure) {
      debugPrint('$failure');
      return false;
    }
  }

  @override
  void dispose() {
    timer?.cancel();
    unawaited(cancel(progress?['taskId'] as int?));
    super.dispose();
  }

  Future<void> rebuild([int? taskId]) async {
    final target = targets?.elementAtOrNull(selected);
    if (target == null) return;
    final references = widget.references(target['language'] as String);
    if (taskId == null) {
      setState(() {
        progress = null;
        error = null;
        overviewTotal = 1 + references.length;
        busy = true;
      });
    }
    try {
      final result = object(
        taskId == null
            ? await widget.engine.call('requestAnalysisRebuild', {
                'selection': target['selection'],
                'references': references,
                'includeSentences': true,
              })
            : await widget.engine.call('getAnalysisRebuild', {
                'taskId': taskId,
              }),
      );
      final id = result['taskId'] as int?;
      if (!mounted) {
        await cancel(id);
        return;
      }
      setState(() {
        progress = result;
        busy = false;
        if (result['state'] == 'failed') error = 'storage.cache.rebuild_failed';
      });
      if (result['state'] == 'pending' && id != null) {
        timer = Timer(
          const Duration(milliseconds: 450),
          () => unawaited(rebuild(id)),
        );
      }
    } catch (failure) {
      debugPrint('$failure');
      final canceled = await cancel(taskId);
      if (mounted)
        setState(() {
          if (canceled) progress = null;
          busy = false;
          error = 'storage.cache.rebuild_failed';
        });
    }
  }

  String rangeLabel(Json target) {
    final t = widget.t;
    final start = target['start'] as int?;
    if (start == null) return t('storage.cache.whole_article');
    final end = target['end'] as int;
    return start + 1 == end
        ? t('portion.sentence_number', {'number': end})
        : t('portion.sentence_range', {'start': start + 1, 'end': end});
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final state = progress?['state'];
    final finished = state == 'ready' || state == 'partial';
    final pending = busy || state == 'pending';
    final summary = progress?['summary'];
    final sentences = progress?['sentenceProgress'];
    final sentenceTotal = sentences?['total'] as int? ?? 0;
    final hasSentences = sentenceTotal > 0;
    final prepared = hasSentences
        ? sentences['prepared'] as int
        : summary == null
        ? 0
        : 1 + object(summary['translations']).length;
    final processed = hasSentences ? sentences['processed'] as int : prepared;
    final total = hasSentences ? sentenceTotal : overviewTotal;
    final status = switch (state) {
      'ready' => 'storage.cache.rebuild_ready',
      'partial' => 'storage.cache.rebuild_partial',
      _ when pending => 'storage.cache.analyzing_selected_portion',
      _ => 'storage.cache.rebuild_unavailable',
    };
    final options = targets ?? const <Json>[];
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(widget.title, style: Theme.of(context).textTheme.titleLarge),
            const SizedBox(height: 10),
            if (options.isNotEmpty) ...[
              Text(t('storage.cache.range')),
              DropdownButton<int>(
                value: selected,
                isExpanded: true,
                onChanged: pending || finished
                    ? null
                    : (value) {
                        if (value != null) setState(() => selected = value);
                      },
                items: [
                  for (final (index, target) in options.indexed)
                    DropdownMenuItem(
                      value: index,
                      child: Text(rangeLabel(target)),
                    ),
                ],
              ),
            ],
            if (pending || progress != null) ...[
              Text(t(status)),
              const SizedBox(height: 8),
              LinearProgressIndicator(value: prepared / total),
              const SizedBox(height: 8),
              Semantics(
                liveRegion: true,
                child: Text(
                  t(
                    hasSentences
                        ? 'storage.cache.prepared_sentences'
                        : 'storage.cache.prepared_outputs',
                    {'current': prepared, 'total': total},
                  ),
                ),
              ),
              if (!pending && processed > prepared)
                Text(
                  t('storage.cache.incomplete_sentences', {
                    'count': processed - prepared,
                  }),
                ),
            ] else if (options.isEmpty && error == null)
              Text(
                t(
                  targets == null
                      ? 'draft.loading'
                      : 'storage.cache.no_rebuild_target',
                ),
              ),
            if (error case final message?)
              Semantics(
                liveRegion: true,
                child: Text(
                  t(message),
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              alignment: WrapAlignment.end,
              children: [
                OutlinedButton(
                  onPressed: widget.onClose,
                  child: Text(
                    t(
                      pending
                          ? 'storage.cache.cancel_analysis'
                          : finished
                          ? 'common.done'
                          : 'common.back',
                    ),
                  ),
                ),
                if (!pending && !finished && options.isNotEmpty)
                  FilledButton(
                    onPressed: rebuild,
                    child: Text(t('storage.cache.reanalyze')),
                  ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
