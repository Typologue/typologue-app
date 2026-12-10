// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

const _markerWidth = 2.0;
const _markerInset = 3.0;
const _markerRadius = Radius.circular(_markerWidth / 2);

class PassageCaret extends StatefulWidget {
  const PassageCaret({
    super.key,
    required this.anchor,
    required this.position,
    required this.layout,
    required this.color,
    required this.child,
  });

  final GlobalKey anchor;
  final (int, int) position;
  final Object layout;
  final Color color;
  final Widget child;

  static Widget clippedMarker(Color color, Widget base) => Stack(
    children: [
      base,
      Positioned(
        top: _markerInset,
        right: 0,
        bottom: _markerInset,
        width: _markerWidth,
        child: IgnorePointer(
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: color,
              borderRadius: const BorderRadius.all(_markerRadius),
            ),
          ),
        ),
      ),
    ],
  );

  @override
  State<PassageCaret> createState() => _PassageCaretState();
}

class _PassageCaretState extends State<PassageCaret>
    with SingleTickerProviderStateMixin {
  final _passage = GlobalKey();
  final _geometry = _CaretGeometry();
  late final _motion = AnimationController(
    vsync: this,
    value: 1,
    duration: const Duration(milliseconds: 90),
  );
  BoxConstraints? _constraints;
  bool _reduceMotion = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _reduceMotion = MediaQuery.disableAnimationsOf(context);
    if (_reduceMotion) _motion.value = 1;
  }

  @override
  void didUpdateWidget(PassageCaret oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.layout != oldWidget.layout) {
      _geometry.clear();
      _motion.value = 1;
    } else if (widget.position != oldWidget.position) {
      final (sentence, unit) = widget.position;
      final (oldSentence, oldUnit) = oldWidget.position;
      if (!_reduceMotion && sentence == oldSentence && unit > oldUnit) {
        _motion.forward(from: 0);
      } else {
        _motion.value = 1;
      }
    }
  }

  @override
  void dispose() {
    _motion.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, constraints) {
      if (constraints != _constraints) {
        _geometry.clear();
        _constraints = constraints;
      }
      return CustomPaint(
        key: _passage,
        foregroundPainter: _CaretPainter(
          passage: _passage,
          anchor: widget.anchor,
          position: widget.position,
          color: widget.color,
          motion: _motion,
          geometry: _geometry,
        ),
        child: RepaintBoundary(child: widget.child),
      );
    },
  );
}

class _CaretGeometry {
  (int, int)? position;
  Rect? target;
  Rect? from;
  Rect? drawn;

  void clear() {
    position = null;
    target = null;
    from = null;
    drawn = null;
  }
}

class _CaretPainter extends CustomPainter {
  _CaretPainter({
    required this.passage,
    required this.anchor,
    required this.position,
    required this.color,
    required this.motion,
    required this.geometry,
  }) : super(repaint: motion);

  final GlobalKey passage;
  final GlobalKey anchor;
  final (int, int) position;
  final Color color;
  final Animation<double> motion;
  final _CaretGeometry geometry;

  @override
  void paint(Canvas canvas, Size size) {
    // The previous anchor can still be registered during the frame that removes it.
    final element = anchor.currentContext;
    final base = element is Element ? element.renderObject : null;
    final surface = passage.currentContext?.findRenderObject();
    if (base is! RenderBox ||
        !base.attached ||
        !base.hasSize ||
        surface == null) {
      geometry.clear();
      return;
    }
    final bounds = MatrixUtils.transformRect(
      base.getTransformTo(surface),
      Offset.zero & base.size,
    );
    final target = Rect.fromLTRB(
      bounds.right - _markerWidth,
      bounds.top + _markerInset,
      bounds.right,
      bounds.bottom - _markerInset,
    );
    if (target != geometry.target || position != geometry.position) {
      final previous = geometry.target;
      final sameRow =
          previous != null &&
          (target.top - previous.top).abs() < 1 &&
          target.right > previous.right;
      geometry.from =
          position != geometry.position && sameRow && motion.value < 1
          ? geometry.drawn
          : null;
      geometry.position = position;
      geometry.target = target;
    }
    final fraction = Curves.easeOut.transform(motion.value);
    final drawn = Rect.lerp(geometry.from ?? target, target, fraction)!;
    geometry.drawn = drawn;
    canvas.drawRRect(
      RRect.fromRectAndRadius(drawn, _markerRadius),
      Paint()..color = color,
    );
  }

  @override
  bool shouldRepaint(_CaretPainter oldDelegate) => true;
}
