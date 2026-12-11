import 'dart:math' as math;

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'appearance.dart';
import 'passage_caret.dart';

final _trailingPunctuation = RegExp(
  r'^[\u3002\u3001\uff01\uff1f\uff0e\uff0c\uff1a\uff1b\u300d\u300f\uff09\u3011\u3009\u300b\u3015\u30fb\u2026\u201d\u2019.,!?;:)\]]+$',
);

bool isTrailingPunctuation(String text) =>
    text.isNotEmpty && _trailingPunctuation.hasMatch(text);

List<Widget> groupTrailingPunctuationWidgets(
  List<({String text, List<Widget> widgets})> items,
) {
  final out = <Widget>[];
  for (var i = 0; i < items.length; i++) {
    var end = i + 1;
    if (items[i].text.trim().isNotEmpty) {
      while (end < items.length && isTrailingPunctuation(items[end].text)) {
        end++;
      }
    }
    final head = items[i].widgets;
    if (end > i + 1 && head.isNotEmpty) {
      if (head.length > 1) {
        out.addAll(head.sublist(0, head.length - 1));
      }
      out.add(
        Row(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            head.last,
            for (var j = i + 1; j < end; j++) ...items[j].widgets,
          ],
        ),
      );
      i = end - 1;
    } else {
      out.addAll(head);
    }
  }
  return out;
}

Widget? dialogueSpeaker(Object? name, [Object? previous]) {
  if (name is! String || name.isEmpty || name == previous) return null;
  return Padding(
    padding: const EdgeInsets.only(top: 4, bottom: 2),
    child: Text(
      name,
      style: const TextStyle(fontSize: 14, fontWeight: FontWeight.w700),
    ),
  );
}

typedef ReadingPart = ({String text, String kana, String romaji});

enum TypingKeyRole { done, next, upcoming }

typedef TypingWindowKey = ({
  String ch,
  TypingKeyRole role,
  bool wordEnd,
  double opacity,
});

class TypingSequenceWindow {
  const TypingSequenceWindow({
    required this.items,
    required this.start,
    required this.end,
    required this.total,
    required this.cursor,
    required this.clippedLeft,
    required this.clippedRight,
    required this.maxChars,
  });

  final List<TypingWindowKey> items;
  final int start;
  final int end;
  final int total;
  final int cursor;
  final bool clippedLeft;
  final bool clippedRight;
  final int maxChars;

  static TypingSequenceWindow compute({
    required List<List<String>> unitKeys,
    required int activeUnit,
    required String typed,
    required String activeHint,
    required int maxChars,
  }) {
    final limit = math.max(1, maxChars);
    final raw = <({String ch, TypingKeyRole role, bool wordEnd})>[];
    var cursor = -1;
    final typedCount = typed.runes.length;
    for (var u = 0; u < unitKeys.length; u++) {
      final keys = unitKeys[u];
      if (keys.isEmpty) continue;
      final seq = u == activeUnit
          ? (activeHint.isNotEmpty ? activeHint : keys.first)
          : keys.first;
      if (seq.isEmpty) continue;
      final chars = seq.runes.map(String.fromCharCode).toList();
      final isSpaceUnit = seq.trim().isEmpty;
      var nextHasSpace = false;
      for (var k = u + 1; k < unitKeys.length; k++) {
        if (unitKeys[k].isNotEmpty) {
          nextHasSpace = unitKeys[k].first.trim().isEmpty;
          break;
        }
      }
      for (var c = 0; c < chars.length; c++) {
        var role = TypingKeyRole.upcoming;
        if (u < activeUnit) {
          role = TypingKeyRole.done;
        } else if (u == activeUnit) {
          if (c < typedCount) {
            role = TypingKeyRole.done;
          } else if (c == typedCount) {
            role = TypingKeyRole.next;
            if (cursor < 0) cursor = raw.length;
          }
        }
        raw.add((
          ch: chars[c],
          role: role,
          wordEnd: c == chars.length - 1 && !isSpaceUnit && !nextHasSpace,
        ));
      }
    }
    if (cursor < 0) cursor = raw.length;
    final total = raw.length;
    var start = 0;
    var end = total;
    if (total > limit) {
      final lead = (limit - 1) ~/ 2;
      start = (cursor - lead).clamp(0, total - limit);
      end = math.min(total, start + limit);
    }
    final clippedLeft = start > 0;
    final clippedRight = end < total;
    final visible = <TypingWindowKey>[];
    for (var i = start; i < end; i++) {
      final item = raw[i];
      final offset = i - start;
      final distRight = (end - 1) - i;
      var opacity = 1.0;
      if (item.role != TypingKeyRole.next) {
        if (clippedLeft) {
          if (limit < 10) {
            if (offset == 0) {
              opacity = math.min(opacity, 0.32);
            }
          } else {
            if (offset == 0) {
              opacity = math.min(opacity, 0.24);
            } else if (offset == 1) {
              opacity = math.min(opacity, 0.56);
            } else if (offset == 2) {
              opacity = math.min(opacity, 0.80);
            }
          }
        }
        if (clippedRight) {
          if (limit < 10) {
            if (distRight == 0) {
              opacity = math.min(opacity, 0.32);
            } else if (distRight == 1) {
              opacity = math.min(opacity, 0.65);
            }
          } else {
            if (distRight == 0) {
              opacity = math.min(opacity, 0.24);
            } else if (distRight == 1) {
              opacity = math.min(opacity, 0.56);
            } else if (distRight == 2) {
              opacity = math.min(opacity, 0.80);
            }
          }
        }
      }
      visible.add((
        ch: item.ch,
        role: item.role,
        wordEnd: item.wordEnd && i < end - 1,
        opacity: opacity,
      ));
    }
    return TypingSequenceWindow(
      items: visible,
      start: start,
      end: end,
      total: total,
      cursor: cursor,
      clippedLeft: clippedLeft,
      clippedRight: clippedRight,
      maxChars: limit,
    );
  }
}

class FocusTypingStrip extends StatelessWidget {
  const FocusTypingStrip({
    super.key,
    required this.window,
    required this.compact,
    this.rejected = false,
  });

  final TypingSequenceWindow window;
  final bool compact;
  final bool rejected;

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final fontSize = compact ? 26.0 : 32.0;
    final minHeight = compact ? 50.0 : 60.0;
    if (window.items.isEmpty) {
      return SizedBox(height: minHeight);
    }
    return ExcludeSemantics(
      child: Container(
        constraints: BoxConstraints(minHeight: minHeight),
        padding: EdgeInsets.symmetric(
          horizontal: compact ? 12 : 18,
          vertical: compact ? 7 : 8,
        ),
        decoration: BoxDecoration(
          color: rejected ? palette.rejected : palette.raised,
          border: Border.all(
            color: rejected ? palette.accent : palette.border,
          ),
          borderRadius: BorderRadius.circular(12),
        ),
        alignment: Alignment.center,
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: Row(
            mainAxisSize: MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              for (final item in window.items) _buildKey(item, fontSize, palette),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildKey(
    TypingWindowKey item,
    double fontSize,
    StudyPalette palette,
  ) {
    final isSpace = item.ch == ' ';
    final text = isSpace ? '\u00b7' : item.ch;
    final isNext = item.role == TypingKeyRole.next;
    final isDone = item.role == TypingKeyRole.done;
    final color = isNext ? palette.accent : palette.ink;
    final baseOpacity = isNext
        ? 1.0
        : isDone
        ? (isSpace ? 0.55 : 1.0)
        : (isSpace ? 0.22 : 0.36);
    final effectiveOpacity = (item.opacity * baseOpacity).clamp(0.12, 1.0);
    Widget glyph = Text(
      text,
      maxLines: 1,
      softWrap: false,
      style: TextStyle(
        fontFamily: 'monospace',
        fontSize: fontSize,
        height: 1.15,
        letterSpacing: compact ? 1.2 : 1.8,
        fontWeight: isNext
            ? FontWeight.w800
            : isDone
            ? FontWeight.w700
            : FontWeight.w500,
        color: color,
        decoration: isNext ? TextDecoration.underline : null,
        decorationColor: palette.accent,
        decorationThickness: 2.2,
      ),
    );
    if (isNext) {
      glyph = DecoratedBox(
        decoration: BoxDecoration(
          color: palette.tint,
          borderRadius: BorderRadius.circular(6),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
          child: glyph,
        ),
      );
    } else if (isSpace) {
      glyph = Padding(
        padding: const EdgeInsets.symmetric(horizontal: 3),
        child: glyph,
      );
    }
    if (item.wordEnd) {
      glyph = Padding(
        padding: EdgeInsets.only(right: fontSize * 0.28),
        child: glyph,
      );
    }
    if (effectiveOpacity < 0.999) {
      glyph = Opacity(opacity: effectiveOpacity, child: glyph);
    }
    return glyph;
  }
}

class ReadingWord {
  const ReadingWord({
    required this.whole,
    required this.fragments,
    required this.fontSize,
    this.active = false,
    this.done = true,
    this.rejected = false,
    this.hint = '',
    this.typed = '',
    this.onTap,
  });

  final ReadingPart whole;
  final List<ReadingPart> fragments;
  final double fontSize;
  final bool active;
  final bool done;
  final bool rejected;
  final String hint;
  final String typed;
  final VoidCallback? onTap;

  List<Widget> layout(
    BuildContext context,
    double width, {
    bool showKana = true,
    bool showRomaji = true,
    bool showKeyline = true,
    TextStyle? baseTextStyle,
    GlobalKey? caretAnchor,
  }) {
    final palette = StudyPalette.of(context);
    final baseStyle = _style(
      fontSize,
      active
          ? palette.accent
          : done
          ? palette.ink
          : palette.ghost,
    ).merge(baseTextStyle);
    final kanaStyle = _style(12, palette.quiet);
    final romajiStyle = _style(11, palette.accent);
    double measure(ReadingPart part) =>
        [
          _width(context, TextSpan(text: part.text, style: baseStyle)),
          _width(context, TextSpan(text: part.kana, style: kanaStyle)),
          _width(context, TextSpan(text: part.romaji, style: romajiStyle)),
        ].reduce((left, right) => left > right ? left : right).ceilToDouble() +
        4;

    Widget build(
      ReadingPart part,
      double measured, {
      required bool first,
      required bool last,
    }) {
      final segments = part.romaji.contains('(')
          ? [part.romaji]
          : part.romaji.split(' ');
      final caretHere = active && last;
      final clipped = measured > width;
      final base = DecoratedBox(
        key: caretHere && !clipped ? caretAnchor : null,
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(4),
          color: active ? (rejected ? palette.rejected : palette.tint) : null,
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 1),
          child: Text(
            part.text,
            style: baseStyle,
            maxLines: 1,
            softWrap: false,
          ),
        ),
      );
      final marked = caretHere && clipped
          ? PassageCaret.clippedMarker(palette.accent, base)
          : base;
      final core = SizedBox(
        width: measured,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (showRomaji && part.romaji.isNotEmpty)
              SizedBox(
                height: 16,
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.spaceAround,
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    for (final segment in segments)
                      Text(
                        segment,
                        style: romajiStyle,
                        maxLines: 1,
                        softWrap: false,
                      ),
                  ],
                ),
              ),
            if (showKana && part.kana.isNotEmpty)
              SizedBox(
                height: 16,
                child: Align(
                  alignment: Alignment.bottomCenter,
                  child: Text(
                    part.kana,
                    style: kanaStyle,
                    maxLines: 1,
                    softWrap: false,
                  ),
                ),
              ),
            if (onTap != null)
              Semantics(
                label: whole.text,
                button: true,
                child: InkWell(
                  canRequestFocus: first,
                  onTap: onTap,
                  child: ExcludeSemantics(child: marked),
                ),
              )
            else
              marked,
          ],
        ),
      );
      return SizedBox(
        width: math.min(width, measured),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (measured > width)
              SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: core,
              )
            else
              core,
          ],
        ),
      );
    }

    final fullWidth = measure(whole);
    if (fullWidth > width && fragments.isNotEmpty) {
      final measured = fragments.map(measure).toList();
      if (measured.every((part) => part <= width)) {
        return [
          for (final (index, part) in fragments.indexed)
            build(
              part,
              measured[index],
              first: index == 0,
              last: index == fragments.length - 1,
            ),
        ];
      }
    }
    return [build(whole, fullWidth, first: true, last: true)];
  }
}

TextStyle _style(double size, Color color) => TextStyle(
  color: color,
  fontSize: size,
  fontFamily: 'TypologueCJK',
  fontFamilyFallback: const ['TypologueCJK'],
);

double _width(BuildContext context, InlineSpan text) {
  final painter = TextPainter(
    text: text,
    textDirection: Directionality.of(context),
    textScaler: MediaQuery.textScalerOf(context),
    maxLines: 1,
  )..layout();
  final width = painter.width;
  painter.dispose();
  return width;
}
