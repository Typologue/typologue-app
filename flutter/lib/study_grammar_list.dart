// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

typedef _GrammarPosition = ({Object address, int? point, double offset});

class StudyGrammarPosition {
  _GrammarPosition? _saved;
}

class StudyGrammarList extends StatefulWidget {
  StudyGrammarList({
    required this.address,
    required this.content,
    required this.position,
    required this.cards,
  }) : super(key: ValueKey(address));

  final Object address;
  final Object content;
  final StudyGrammarPosition position;
  final List<Widget> cards;

  @override
  State<StudyGrammarList> createState() => _StudyGrammarListState();
}

class _StudyGrammarListState extends State<StudyGrammarList> {
  final _scroll = ScrollController(keepScrollOffset: false);
  final _viewport = GlobalKey();
  final _cards = <GlobalKey>[];

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_rememberPosition);
    _restoreAfterLayout(widget.position._saved);
  }

  @override
  void didUpdateWidget(StudyGrammarList oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.content != widget.content) {
      _rememberPosition();
      _restoreAfterLayout(widget.position._saved);
    }
  }

  Rect? _bounds(GlobalKey key) {
    final render = key.currentContext?.findRenderObject();
    if (render is! RenderBox || !render.attached || !render.hasSize)
      return null;
    return render.localToGlobal(Offset.zero) & render.size;
  }

  void _rememberPosition() {
    final viewport = _bounds(_viewport);
    if (viewport == null || !_scroll.hasClients) return;
    if (_scroll.offset > 0) {
      for (final (point, key) in _cards.indexed) {
        final card = _bounds(key);
        if (card != null && card.bottom > viewport.top) {
          widget.position._saved = (
            address: widget.address,
            point: point,
            offset: card.top - viewport.top,
          );
          return;
        }
      }
    }
    widget.position._saved = (address: widget.address, point: null, offset: 0);
  }

  void _restoreAfterLayout(_GrammarPosition? saved) {
    if (saved == null || saved.address != widget.address) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scroll.hasClients) return;
      final viewport = _bounds(_viewport);
      final point = saved.point;
      final card = point == null || point >= _cards.length
          ? null
          : _bounds(_cards[point]);
      final offset = card != null && viewport != null
          ? _scroll.offset + card.top - viewport.top - saved.offset
          : 0.0;
      final target = offset.clamp(0.0, _scroll.position.maxScrollExtent);
      if ((_scroll.offset - target).abs() > 0.5) _scroll.jumpTo(target);
    });
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    while (_cards.length < widget.cards.length) {
      _cards.add(GlobalKey());
    }
    return ConstrainedBox(
      key: _viewport,
      constraints: BoxConstraints(
        maxHeight: (MediaQuery.sizeOf(context).height * .45).clamp(0.0, 320.0),
      ),
      child: Scrollbar(
        controller: _scroll,
        child: ScrollConfiguration(
          behavior: ScrollConfiguration.of(context).copyWith(scrollbars: false),
          child: SingleChildScrollView(
            controller: _scroll,
            primary: false,
            padding: const EdgeInsetsDirectional.only(end: 6),
            child: Column(
              children: [
                for (final (point, card) in widget.cards.indexed)
                  Padding(
                    key: _cards[point],
                    padding: EdgeInsets.only(top: point == 0 ? 0 : 9),
                    child: card,
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
