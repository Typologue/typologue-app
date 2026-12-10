import 'dart:async';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'bridge.dart';
import 'appearance.dart';
import 'article_overview.dart' show TranslationResultRow;

class SentenceTranslationText extends StatelessWidget {
  const SentenceTranslationText({
    super.key,
    required this.result,
    required this.translate,
    this.dim = false,
  });

  final Json? result;
  final String Function(String) translate;
  final bool dim;

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final text = result?['text'] as String?;
    if (text == null || result?['state'] != 'ready') {
      final pending = result == null || result?['state'] == 'pending';
      return Text(
        translate(
          pending
              ? 'portion.translation_pending'
              : 'portion.translation_unavailable',
        ),
        style: TextStyle(fontSize: 14, color: palette.quiet),
      );
    }
    final origin = result?['provenance'];
    final source = origin == null ? const <String, dynamic>{} : object(origin);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          text,
          style: TextStyle(
            fontSize: 16,
            color: dim ? palette.quiet : palette.ink,
          ),
        ),
        if (source['kind'] == 'localModel' ||
            source['kind'] == 'dedicatedModel')
          Text(
            translate(
              source['kind'] == 'dedicatedModel'
                  ? 'portion.translation_dedicated_model'
                  : 'portion.translation_local_model',
            ),
            style: TextStyle(fontSize: 13, color: palette.quiet),
          ),
        if (source['kind'] == 'corpus' && source['referenceId'] is int)
          TextButton(
            onPressed: () => web.window.open(
              'https://tatoeba.org/en/sentences/show/${source['referenceId']}',
              '_blank',
              'noopener,noreferrer',
            ),
            child: Text(
              "Tatoeba #${source['referenceId']} ${source['contributor']}",
            ),
          ),
      ],
    );
  }
}

class StudySentenceTranslation extends StatefulWidget {
  const StudySentenceTranslation({
    super.key,
    required this.fetch,
    required this.waitForResult,
    required this.translate,
    required this.prepared,
  });

  final Future<Json> Function(bool retryFailed) fetch;
  final Future<void> Function(dynamic cursor) waitForResult;
  final String Function(String) translate;
  final Listenable prepared;

  @override
  State<StudySentenceTranslation> createState() =>
      _StudySentenceTranslationState();
}

class _StudySentenceTranslationState extends State<StudySentenceTranslation> {
  Json? result;
  Timer? initialFetch;
  bool refreshing = false;
  bool preparedWhileRefreshing = false;

  @override
  void initState() {
    super.initState();
    widget.prepared.addListener(refreshPrepared);
    initialFetch = Timer(const Duration(milliseconds: 60), refresh);
  }

  @override
  void didUpdateWidget(covariant StudySentenceTranslation oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.prepared == widget.prepared) return;
    oldWidget.prepared.removeListener(refreshPrepared);
    widget.prepared.addListener(refreshPrepared);
  }

  void refreshPrepared() {
    if (result?['state'] == 'ready') return;
    if (refreshing) {
      preparedWhileRefreshing = true;
    } else {
      initialFetch?.cancel();
      unawaited(refresh());
    }
  }

  Future<void> refresh({bool retryFailed = false}) async {
    if (refreshing) return;
    refreshing = true;
    try {
      while (mounted) {
        preparedWhileRefreshing = false;
        Json next;
        try {
          next = await widget.fetch(retryFailed);
        } catch (failure) {
          debugPrint('$failure');
          next = {'state': 'failed'};
        }
        retryFailed = false;
        if (!mounted) return;
        if (next['state'] == 'pending') {
          await widget.waitForResult(next['cursor']);
        } else if (next['state'] == 'ready' || !preparedWhileRefreshing) {
          setState(() => result = next);
          return;
        }
      }
    } finally {
      refreshing = false;
    }
  }

  @override
  void dispose() {
    widget.prepared.removeListener(refreshPrepared);
    initialFetch?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final failed = result?['state'] == 'failed';
    return TranslationResultRow(
      focusColor: StudyPalette.of(context).accent,
      content: Semantics(
        liveRegion: true,
        child: SentenceTranslationText(
          result: result,
          translate: widget.translate,
        ),
      ),
      retryButton: !failed
          ? null
          : (focus, retainFocus) => Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Semantics(
                  liveRegion: true,
                  child: Text(widget.translate('practice.translation_failed')),
                ),
                TextButton(
                  focusNode: focus,
                  style: TextButton.styleFrom(minimumSize: const Size(0, 44)),
                  onPressed: () {
                    if (refreshing) return;
                    retainFocus();
                    setState(() => result = null);
                    unawaited(refresh(retryFailed: true));
                  },
                  child: Text(widget.translate('practice.translation_retry')),
                ),
              ],
            ),
    );
  }
}
