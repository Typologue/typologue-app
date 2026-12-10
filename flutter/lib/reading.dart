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

const _hintPadding = 2.0;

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
    final input = hint.isEmpty ? null : _layoutHint(context, palette);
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
        width: math.min(
          width,
          math.max(measured, first ? input?.width ?? 0 : 0),
        ),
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
            if (showKeyline)
              SizedBox(
                height: 18,
                child: first && input != null
                    ? _ReadingHint(
                        text: input.text,
                        nextKeyEnd: input.nextKeyEnd,
                      )
                    : null,
              ),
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

  ({TextSpan text, double width, double nextKeyEnd}) _layoutHint(
    BuildContext context,
    StudyPalette palette,
  ) {
    final length = typed.length;
    final next = String.fromCharCode(hint.runes.skip(typed.runes.length).first);
    final end = length + next.length;
    final text = TextSpan(
      style: DefaultTextStyle.of(context).style.copyWith(
        fontSize: 11,
        color: palette.quiet,
        fontFamily: 'monospace',
      ),
      children: [
        TextSpan(
          text: typed,
          style: TextStyle(color: palette.ink),
        ),
        TextSpan(
          text: next,
          style: TextStyle(
            color: palette.accent,
            decoration: TextDecoration.underline,
          ),
        ),
        TextSpan(text: hint.substring(end)),
      ],
    );
    final painter = TextPainter(
      text: text,
      textDirection: TextDirection.ltr,
      textScaler: MediaQuery.textScalerOf(context),
      locale: Localizations.maybeLocaleOf(context),
      maxLines: 1,
    )..layout();
    final width = painter.width.ceilToDouble() + _hintPadding * 2;
    final nextKeyEnd = painter
        .getBoxesForSelection(
          TextSelection(baseOffset: length, extentOffset: end),
        )
        .fold(0.0, (right, box) => math.max(right, box.right));
    painter.dispose();
    return (text: text, width: width, nextKeyEnd: nextKeyEnd);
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

class _ReadingHint extends StatefulWidget {
  const _ReadingHint({required this.text, required this.nextKeyEnd});

  final TextSpan text;
  final double nextKeyEnd;

  @override
  State<_ReadingHint> createState() => _ReadingHintState();
}

class _ReadingHintState extends State<_ReadingHint> {
  final scroll = ScrollController();

  @override
  void dispose() {
    scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!scroll.hasClients) return;
          final position =
              (widget.nextKeyEnd + _hintPadding * 2 - constraints.maxWidth)
                  .clamp(0.0, scroll.position.maxScrollExtent);
          if (position != scroll.offset) scroll.jumpTo(position);
        });
        return SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          controller: scroll,
          child: ConstrainedBox(
            constraints: BoxConstraints(minWidth: constraints.maxWidth),
            child: Center(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: palette.tint,
                  borderRadius: BorderRadius.circular(4),
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: _hintPadding),
                  child: Text.rich(
                    widget.text,
                    textDirection: TextDirection.ltr,
                    maxLines: 1,
                    softWrap: false,
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
