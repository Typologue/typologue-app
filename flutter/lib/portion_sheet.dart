import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart'
    show GestureBinding, PointerScrollEvent, PointerSignalEvent;
// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show ScrollDirection;
import 'package:flutter/services.dart';

import 'bridge.dart';
import 'appearance.dart';
import 'sentence_translation.dart';

typedef PortionRange = ({int start, int end});
typedef PortionReadingAnchor = ({int index, double offset});

class PortionScrollController extends ScrollController {
  PortionReadingAnchor? Function()? _readAnchor;
  PortionReadingAnchor? get readingAnchor => _readAnchor?.call();

  @override
  ScrollPosition createScrollPosition(
    ScrollPhysics physics,
    ScrollContext context,
    ScrollPosition? oldPosition,
  ) => _PortionScrollPosition(
    physics: physics,
    context: context,
    oldPosition: oldPosition,
  );

  void restoreAnchor(double delta) {
    final current = position as _PortionScrollPosition;
    current.restoreAnchor(delta);
  }
}

class _PortionScrollPosition extends ScrollPositionWithSingleContext {
  _PortionScrollPosition({
    required super.physics,
    required super.context,
    super.oldPosition,
  });

  void restoreAnchor(double delta) {
    final offset = (pixels + delta).clamp(minScrollExtent, maxScrollExtent);
    if ((offset - pixels).abs() < 0.01) return;
    // A window replacement changes coordinates during the same reading gesture.
    switch (activity) {
      case DragScrollActivity():
        forcePixels(offset);
      case BallisticScrollActivity(:final velocity):
        forcePixels(offset);
        goBallistic(velocity);
      default:
        jumpTo(offset);
    }
  }
}

class PortionSheet extends StatefulWidget {
  const PortionSheet({
    super.key,
    required this.controller,
    required this.lines,
    required this.range,
    required this.total,
    required this.loading,
    required this.compact,
    required this.translate,
    required this.onStep,
    required this.onDrag,
    required this.onSelect,
    required this.onInteraction,
    required this.windowShift,
    required this.onScrollWindow,
    this.translations,
    this.onVisible,
    this.outerScroll,
    this.initialAnchor,
  });

  final PortionScrollController controller;
  final List<Json> lines;
  final PortionRange range;
  final int total;
  final bool loading;
  final bool compact;
  final String Function(String, [Map<String, Object>]) translate;
  final void Function(String edge, int step) onStep;
  final Future<bool> Function(PortionRange range, int window) onDrag;
  final void Function(int sentence) onSelect;
  final VoidCallback onInteraction;
  final int windowShift;
  final Future<void> Function(int window, bool Function(int, int) showsAnchor)
  onScrollWindow;
  final Map<int, Json>? translations;
  final void Function(List<int>)? onVisible;
  final ScrollController? outerScroll;
  final PortionReadingAnchor? initialAnchor;

  @override
  State<PortionSheet> createState() => _PortionSheetState();
}

class _Drag {
  _Drag(this.pointer, this.start, this.origin) : y = origin;

  final int pointer;
  final bool start;
  final double origin;
  double y;
  bool ended = false;
  Stopwatch? edgeSince;
}

class _PortionSheetState extends State<PortionSheet> {
  static const edgeZone = 38.0;
  final sheet = GlobalKey();
  final rowKeys = <int, GlobalKey>{};
  final handleKeys = {'start': GlobalKey(), 'end': GlobalKey()};
  final handles = {'start': FocusNode(), 'end': FocusNode()};
  _Drag? drag;
  Map<int, Json>? dragTranslations;
  Timer? timer;
  bool busy = false;
  bool viewportPending = false;

  @override
  void initState() {
    super.initState();
    widget.controller._readAnchor = () => readingAnchor(widget.lines);
    widget.controller.addListener(reportViewport);
    widget.outerScroll?.addListener(reportViewport);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (widget.initialAnchor case final anchor?) {
        final rect = box(rowKeys[anchor.index]);
        final viewport = visibleViewport();
        if (rect != null && viewport != null && !viewport.isEmpty) {
          widget.controller.restoreAnchor(
            rect.top - viewport.top - anchor.offset,
          );
          return;
        }
      }
      final rect = box(rowKeys[widget.range.start]);
      final viewport = box(sheet);
      if (rect != null && viewport != null && rect.bottom > viewport.bottom) {
        scrollBy(rect.top - viewport.top - 24);
      }
    });
  }

  @override
  void didUpdateWidget(covariant PortionSheet oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.controller != widget.controller) {
      oldWidget.controller._readAnchor = null;
      widget.controller._readAnchor = () => readingAnchor(widget.lines);
      oldWidget.controller.removeListener(reportViewport);
      widget.controller.addListener(reportViewport);
    }
    if (oldWidget.outerScroll != widget.outerScroll) {
      oldWidget.outerScroll?.removeListener(reportViewport);
      widget.outerScroll?.addListener(reportViewport);
    }
    final changedWindow =
        oldWidget.lines.firstOrNull?['index'] !=
        widget.lines.firstOrNull?['index'];
    final changedBoundary = oldWidget.range != widget.range;
    final changedCoverage =
        !changedWindow &&
        oldWidget.lines.length == widget.lines.length &&
        oldWidget.lines.indexed.any(
          (row) => row.$2['coverage'] != widget.lines[row.$1]['coverage'],
        );
    final layoutChanged =
        drag == null &&
        (changedCoverage ||
            !identical(oldWidget.translations, widget.translations));
    if (!changedWindow && !changedBoundary && !layoutChanged) return;

    final shiftedWindow = oldWidget.windowShift != widget.windowShift;
    final preserveOffset =
        shiftedWindow ||
        drag != null ||
        !changedWindow && (layoutChanged || changedBoundary);
    final anchor = preserveOffset ? readingAnchor(oldWidget.lines) : null;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !widget.controller.hasClients) return;
      final updated = anchor == null ? null : box(rowKeys[anchor.index]);
      final viewport = anchor == null ? null : visibleViewport();
      if (updated != null &&
          anchor != null &&
          viewport != null &&
          !viewport.isEmpty) {
        widget.controller.restoreAnchor(
          updated.top - viewport.top - anchor.offset,
        );
      } else if (drag == null && changedWindow && !shiftedWindow) {
        widget.controller.jumpTo(0);
      }
      for (final entry in handles.entries) {
        final key = handleKeys[entry.key];
        final context = key?.currentContext;
        if (changedBoundary &&
            !shiftedWindow &&
            drag == null &&
            entry.value.hasFocus &&
            context != null) {
          final above = (box(key)?.top ?? 0) < (box(sheet)?.top ?? 0);
          unawaited(
            Scrollable.ensureVisible(
              context,
              alignmentPolicy: above
                  ? ScrollPositionAlignmentPolicy.keepVisibleAtStart
                  : ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
            ),
          );
        }
      }
      final live = widget.lines.map((line) => line['index'] as int).toSet();
      rowKeys.removeWhere((index, _) => !live.contains(index));
    });
  }

  Rect? visibleViewport() =>
      box(sheet)?.intersect(Offset.zero & MediaQuery.sizeOf(context));

  PortionReadingAnchor? readingAnchor(List<Json> lines) {
    final viewport = visibleViewport();
    if (viewport == null || viewport.isEmpty) return null;
    for (final line in lines) {
      final index = line['index'] as int;
      final row = box(rowKeys[index]);
      if (row != null && row.bottom > viewport.top && row.top < viewport.bottom)
        return (index: index, offset: row.top - viewport.top);
    }
    return null;
  }

  int? adjacentWindow(double movement, ScrollMetrics metrics, double margin) {
    if (drag != null || widget.loading || widget.lines.isEmpty || movement == 0)
      return null;
    final first = widget.lines.first['index'] as int;
    final after = (widget.lines.last['index'] as int) + 1;
    final advance = math.max(1, widget.lines.length ~/ 2);
    if (movement < 0 && metrics.extentBefore <= margin && first > 0) {
      return math.max(0, first - advance);
    }
    if (movement > 0 && metrics.extentAfter <= margin && after < widget.total) {
      return first + advance;
    }
    return null;
  }

  void requestWindow(int window) {
    unawaited(
      widget.onScrollWindow(window, (first, after) {
        if (!mounted || drag != null || widget.loading) return false;
        final index = readingAnchor(widget.lines)?.index;
        return index != null && index >= first && index < after;
      }),
    );
  }

  bool onScroll(ScrollNotification notification) {
    if (notification.depth != 0 || !widget.controller.hasClients) return false;
    final movement = switch (notification) {
      ScrollUpdateNotification(:final scrollDelta) => scrollDelta ?? 0.0,
      OverscrollNotification(:final overscroll) => overscroll,
      _ => 0.0,
    };
    final direction = widget.controller.position.userScrollDirection;
    if (direction == ScrollDirection.forward && movement < 0 ||
        direction == ScrollDirection.reverse && movement > 0) {
      final viewport = notification.metrics.viewportDimension;
      final window = adjacentWindow(
        movement,
        notification.metrics,
        viewport / 3,
      );
      if (window != null) requestWindow(window);
    }
    return false;
  }

  void onWheel(PointerSignalEvent event) {
    if (event is! PointerScrollEvent || !widget.controller.hasClients) return;
    final window = adjacentWindow(
      event.scrollDelta.dy,
      widget.controller.position,
      0,
    );
    if (window == null) return;
    // At its extent the inner scrollable leaves the wheel available to the
    // enclosing page. Keep it in the sheet while source sentences remain.
    GestureBinding.instance.pointerSignalResolver.register(event, (_) {
      event.respond(allowPlatformDefault: false);
      requestWindow(window);
    });
  }

  @override
  void dispose() {
    timer?.cancel();
    widget.controller._readAnchor = null;
    widget.controller.removeListener(reportViewport);
    widget.outerScroll?.removeListener(reportViewport);
    for (final handle in handles.values) {
      handle.dispose();
    }
    super.dispose();
  }

  void reportViewport() {
    if (viewportPending || widget.onVisible == null || drag != null) return;
    viewportPending = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      viewportPending = false;
      if (!mounted ||
          drag != null ||
          widget.loading ||
          widget.onVisible == null)
        return;
      final visible = visibleViewport();
      if (visible == null) return;
      final indexes = <int>[];
      for (final line in widget.lines) {
        final index = line['index'] as int;
        final row = box(rowKeys[index]);
        if (row != null && row.bottom > visible.top && row.top < visible.bottom)
          indexes.add(index);
      }
      widget.onVisible!(indexes);
    });
  }

  Rect? box(GlobalKey? key) {
    final render = key?.currentContext?.findRenderObject();
    if (render is! RenderBox || !render.hasSize) return null;
    return render.localToGlobal(Offset.zero) & render.size;
  }

  void scrollBy(double delta) {
    final position = widget.controller.position;
    widget.controller.jumpTo(
      (position.pixels + delta).clamp(0, position.maxScrollExtent),
    );
  }

  void stop() {
    final state = drag;
    timer?.cancel();
    if (!mounted) return;
    setState(() {
      drag = null;
      dragTranslations = null;
    });
    if (state?.ended == true) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && drag == null)
          handles[state!.start ? 'start' : 'end']!.requestFocus();
      });
    }
  }

  void dragStart(PointerDownEvent event, bool start) {
    if (event.buttons != 1 || drag?.ended == false || busy || widget.loading)
      return;
    widget.onInteraction();
    handles[start ? 'start' : 'end']!.requestFocus();
    timer?.cancel();
    setState(() {
      drag = _Drag(event.pointer, start, event.position.dy);
      dragTranslations = widget.translations;
    });
    timer = Timer.periodic(
      const Duration(milliseconds: 22),
      (_) => updateDrag(),
    );
  }

  void dragMove(PointerEvent event) {
    final state = drag;
    if (state == null || state.pointer != event.pointer) return;
    state.y = event.position.dy;
    if (event is PointerUpEvent) state.ended = true;
  }

  Future<void> updateDrag() async {
    final state = drag;
    final viewport = box(sheet);
    if (state == null ||
        busy ||
        widget.loading ||
        viewport == null ||
        widget.lines.isEmpty)
      return;
    if ((state.y - state.origin).abs() >= 4) {
      final first = widget.lines.first['index'] as int;
      final after = (widget.lines.last['index'] as int) + 1;
      final y = state.y.clamp(viewport.top + 2, viewport.bottom - 2);
      final above = viewport.top + edgeZone - y;
      final below = y - (viewport.bottom - edgeZone);
      var window = first;
      final position = widget.controller.position;
      final increment = math.max(1, widget.lines.length ~/ 2);
      if (above > 0 || below > 0) {
        state.edgeSince ??= Stopwatch()..start();
      } else {
        state.edgeSince = null;
      }
      if (!state.ended && (state.edgeSince?.elapsedMilliseconds ?? 0) >= 180) {
        if (above > 0 && position.pixels > 1) {
          scrollBy(-(above / 3).ceilToDouble());
        } else if (below > 0 && position.extentAfter > 1) {
          scrollBy((below / 3).ceilToDouble());
        } else if (above > 0 &&
            first > 0 &&
            (state.start || widget.range.start < first)) {
          window = math.max(0, first - increment);
        } else if (below > 0 &&
            after < widget.total &&
            (!state.start || widget.range.end > after)) {
          window = first + increment;
        }
      }
      var nearest = after - 1;
      for (final line in widget.lines) {
        final index = line['index'] as int;
        if ((box(rowKeys[index])?.bottom ?? 0) > y) {
          nearest = index;
          break;
        }
      }
      final range = state.start
          ? (
              start: math.min(widget.range.end - 1, nearest),
              end: widget.range.end,
            )
          : (
              start: widget.range.start,
              end: math.max(widget.range.start + 1, nearest + 1),
            );
      if (range != widget.range || window != first) {
        busy = true;
        final result = await widget.onDrag(range, window);
        busy = false;
        if (!result && identical(drag, state)) stop();
        return;
      }
    }
    if (state.ended) stop();
  }

  Widget handle(bool start) {
    final palette = StudyPalette.of(context);
    final edge = start ? 'start' : 'end';
    final range = widget.range;
    final value = start ? range.start + 1 : range.end;
    final minimum = start ? 1 : range.start + 1;
    final maximum = start ? range.end : widget.total;
    final translate = widget.translate;
    return Focus(
      key: handleKeys[edge],
      focusNode: handles[edge],
      onFocusChange: (_) {
        if (mounted) setState(() {});
      },
      onKeyEvent: (_, event) {
        if (event is! KeyDownEvent || widget.loading)
          return KeyEventResult.ignored;
        final step = switch (event.logicalKey) {
          LogicalKeyboardKey.arrowUp || LogicalKeyboardKey.arrowLeft => -1,
          LogicalKeyboardKey.arrowDown || LogicalKeyboardKey.arrowRight => 1,
          _ => 0,
        };
        if (step == 0) return KeyEventResult.ignored;
        widget.onStep(edge, step);
        return KeyEventResult.handled;
      },
      child: Semantics(
        slider: true,
        label: translate('portion.drag_$edge'),
        value: '$value',
        increasedValue: value < maximum ? '${value + 1}' : null,
        decreasedValue: value > minimum ? '${value - 1}' : null,
        onIncrease: !widget.loading && value < maximum
            ? () => widget.onStep(edge, 1)
            : null,
        onDecrease: !widget.loading && value > minimum
            ? () => widget.onStep(edge, -1)
            : null,
        child: Listener(
          behavior: HitTestBehavior.opaque,
          onPointerDown: (event) => dragStart(event, start),
          child: MouseRegion(
            cursor: SystemMouseCursors.resizeUpDown,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minWidth: 64, minHeight: 44),
              child: Align(
                widthFactor: 1,
                heightFactor: 1,
                alignment: start ? Alignment.topCenter : Alignment.bottomCenter,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: palette.action,
                    borderRadius: BorderRadius.circular(16),
                    boxShadow: handles[edge]!.hasFocus
                        ? [BoxShadow(color: palette.accent, spreadRadius: 2)]
                        : null,
                  ),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 8,
                      vertical: 4,
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        const Icon(
                          Icons.drag_handle,
                          color: StudyPalette.onAction,
                          size: 14,
                        ),
                        const SizedBox(width: 4),
                        Text(
                          translate('portion.$edge'),
                          style: const TextStyle(
                            color: StudyPalette.onAction,
                            fontSize: 13,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    reportViewport();
    final canScrollWindow =
        widget.lines.isNotEmpty &&
        (widget.lines.first['index'] != 0 ||
            widget.lines.last['index'] != widget.total - 1);
    return SizedBox(
      key: sheet,
      height: widget.compact ? 170 : 340,
      child: Listener(
        onPointerMove: dragMove,
        onPointerUp: dragMove,
        onPointerSignal: onWheel,
        onPointerCancel: (event) {
          if (drag?.pointer == event.pointer) stop();
        },
        child: NotificationListener<ScrollNotification>(
          onNotification: onScroll,
          child: Scrollbar(
            controller: widget.controller,
            child: SingleChildScrollView(
              controller: widget.controller,
              physics: drag != null
                  ? const NeverScrollableScrollPhysics()
                  : canScrollWindow
                  ? const AlwaysScrollableScrollPhysics()
                  : null,
              child: Column(
                children: [
                  for (final (row, line) in widget.lines.indexed) ...[
                    if (line['chapter'] != null &&
                        (row == 0 ||
                            line['chapter'] !=
                                widget.lines[row - 1]['chapter']))
                      Align(
                        alignment: Alignment.centerLeft,
                        child: Padding(
                          padding: const EdgeInsets.fromLTRB(14, 8, 14, 4),
                          child: Text(
                            line['chapter'] as String,
                            style: const TextStyle(
                              fontSize: 15,
                              fontWeight: FontWeight.bold,
                            ),
                          ),
                        ),
                      ),
                    sentence(line),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget sentence(Json line) {
    final palette = StudyPalette.of(context);
    final index = line['index'] as int;
    final range = widget.range;
    final selected = index >= range.start && index < range.end;
    final canSelect = !selected && line['coverage'] == 'skipped';
    final start = selected && index == range.start;
    final end = selected && index + 1 == range.end;
    final translations = drag == null ? widget.translations : dragTranslations;
    final status = switch (line['coverage']) {
      'skipped' => 'portion.sentence_skipped',
      'unknown' => 'portion.sentence_coverage_unknown',
      'automatic' => 'portion.sentence_automatic',
      _ => null,
    };
    final original = Text(
      line['text'] as String,
      style: TextStyle(
        fontSize: widget.compact ? 18 : 23,
        height: 1.65,
        color: selected ? palette.ink : palette.quiet,
      ),
    );
    final source = status == null
        ? original
        : Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              original,
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Wrap(
                  spacing: 6,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Text(
                      widget.translate(status),
                      style: TextStyle(fontSize: 13, color: palette.ink),
                    ),
                    if (canSelect)
                      TextButton(
                        style: TextButton.styleFrom(
                          minimumSize: const Size(44, 44),
                        ),
                        onPressed: widget.loading || drag != null
                            ? null
                            : () => widget.onSelect(index),
                        child: Text(
                          widget.translate('portion.select_sentence'),
                          semanticsLabel: widget.translate(
                            'portion.select_sentence_number',
                            {'number': index + 1},
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          );
    final translation = SentenceTranslationText(
      result: translations?[index],
      translate: widget.translate,
      dim: !selected,
    );
    return Stack(
      key: rowKeys.putIfAbsent(index, GlobalKey.new),
      children: [
        Container(
          width: double.infinity,
          decoration: BoxDecoration(
            color: selected ? palette.tint : palette.panel,
            border: Border(
              top: BorderSide(
                color: start ? palette.accent : Colors.transparent,
              ),
              bottom: BorderSide(
                color: end ? palette.accent : Colors.transparent,
              ),
            ),
          ),
          padding: EdgeInsets.fromLTRB(
            14,
            start ? 26 : 7,
            14,
            end
                ? 26
                : line['paragraphEnd'] == true
                ? 13
                : 7,
          ),
          child: translations == null
              ? source
              : widget.compact
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [source, const SizedBox(height: 5), translation],
                )
              : Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(child: source),
                    const SizedBox(width: 18),
                    Expanded(
                      child: Container(
                        padding: const EdgeInsets.only(left: 18),
                        decoration: BoxDecoration(
                          border: Border(
                            left: BorderSide(color: palette.border),
                          ),
                        ),
                        child: translation,
                      ),
                    ),
                  ],
                ),
        ),
        if (start) Positioned(left: 13, top: 0, child: handle(true)),
        if (end) Positioned(right: 13, bottom: 0, child: handle(false)),
      ],
    );
  }
}
