import 'dart:async';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';

class SpeakerButton extends StatefulWidget {
  const SpeakerButton({
    super.key,
    required this.label,
    required this.onPressed,
    this.tooltip,
    this.color,
  });

  final String label;
  final String? tooltip;
  final Color? color;
  final VoidCallback? onPressed;

  @override
  State<SpeakerButton> createState() => _SpeakerButtonState();
}

class _SpeakerButtonState extends State<SpeakerButton> {
  final _tooltip = GlobalKey<TooltipState>();
  bool _focused = false;

  void _onFocusChange(bool focused) {
    _focused = focused;
    if (!focused) {
      Tooltip.dismissAllToolTips();
      return;
    }
    // Let the previously focused speaker dismiss its own tooltip first.
    scheduleMicrotask(() {
      if (mounted && _focused) _tooltip.currentState?.ensureTooltipVisible();
    });
  }

  @override
  Widget build(BuildContext context) => Focus(
    canRequestFocus: false,
    onFocusChange: _onFocusChange,
    child: Tooltip(
      key: _tooltip,
      message: widget.tooltip ?? widget.label,
      excludeFromSemantics: true,
      child: MergeSemantics(
        child: Semantics(
          label: widget.label,
          child: IconButton(
            constraints: const BoxConstraints.tightFor(width: 48, height: 48),
            color: widget.color,
            onPressed: widget.onPressed,
            icon: const Icon(Icons.volume_up_rounded),
          ),
        ),
      ),
    ),
  );
}
