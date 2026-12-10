import 'package:flutter/widgets.dart';

import 'bridge.dart';

typedef SummaryTranslationRetry = ({String reference, String digest});

class TranslationResultRow extends StatefulWidget {
  const TranslationResultRow({
    super.key,
    required this.content,
    required this.focusColor,
    this.retryButton,
  });

  final Widget content;
  final Color focusColor;
  final Widget Function(FocusNode, VoidCallback)? retryButton;

  @override
  State<TranslationResultRow> createState() => _TranslationResultRowState();
}

class _TranslationResultRowState extends State<TranslationResultRow> {
  final statusFocus = FocusNode(skipTraversal: true);
  final retryFocus = FocusNode();

  void retainFocus() {
    if (retryFocus.hasPrimaryFocus &&
        FocusManager.instance.highlightMode == FocusHighlightMode.traditional) {
      statusFocus.requestFocus();
    }
  }

  @override
  void didUpdateWidget(covariant TranslationResultRow oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.retryButton != null && widget.retryButton == null) {
      retainFocus();
    } else if (oldWidget.retryButton == null &&
        widget.retryButton != null &&
        statusFocus.hasPrimaryFocus) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted &&
            widget.retryButton != null &&
            statusFocus.hasPrimaryFocus) {
          retryFocus.requestFocus();
        }
      });
    }
  }

  @override
  void dispose() {
    statusFocus.dispose();
    retryFocus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MergeSemantics(
    child: Focus(
      focusNode: statusFocus,
      includeSemantics: widget.retryButton == null,
      onFocusChange: (_) => setState(() {}),
      child:
          widget.retryButton?.call(retryFocus, retainFocus) ??
          DecoratedBox(
            decoration: BoxDecoration(
              borderRadius: BorderRadius.circular(4),
              border: statusFocus.hasPrimaryFocus
                  ? Border.all(
                      color: widget.focusColor,
                      width: 2,
                      strokeAlign: BorderSide.strokeAlignOutside,
                    )
                  : null,
            ),
            child: widget.content,
          ),
    ),
  );
}

Future<void> observeArticleOverview(
  Engine engine,
  Json selection,
  List<String> references, {
  required bool Function() isCurrent,
  required Json? Function() currentResult,
  required ValueChanged<Json> onResult,
  bool retry = false,
  SummaryTranslationRetry? retryTranslation,
}) async {
  while (isCurrent()) {
    Json result;
    try {
      result = object(
        await engine.call('overviewAnalysis', {
          'selection': selection,
          'references': references,
          'retry': retry,
          if (retryTranslation != null)
            'retryTranslation': {
              'reference': retryTranslation.reference,
              'digest': retryTranslation.digest,
            },
        }),
      );
    } catch (failure) {
      if (!isCurrent()) return;
      debugPrint(failure.toString());
      if (retryTranslation != null &&
          practiceFailureCode(failure) == 'revision_changed') {
        retry = false;
        retryTranslation = null;
        continue;
      }
      final previous = currentResult();
      if (retryTranslation == null) {
        result = {'state': 'failed', 'summary': previous?['summary']};
      } else {
        final states = {
          ...object(previous?['translationStates'] ?? const {}),
          retryTranslation.reference: 'failed',
        };
        result = {
          ...?previous,
          'state': states.containsValue('pending') ? 'pending' : 'failed',
          'translationStates': states,
        };
      }
    }
    if (!isCurrent()) return;
    onResult(result);
    if (result['state'] != 'pending') return;
    retry = false;
    if (result['cursor'] case final Map cursor) {
      try {
        await engine.call('waitForOverview', object(cursor));
        continue;
      } catch (failure) {
        if (isCurrent()) debugPrint(failure.toString());
      }
    }
    if (isCurrent())
      await Future<void>.delayed(const Duration(milliseconds: 750));
  }
}
