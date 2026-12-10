import 'package:flutter/foundation.dart' show ValueListenable;
// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'appearance.dart';
import 'daily_study.dart' show Translate;

typedef DiscoverySourceChoice = ({String? source, double? manageScroll});

class DiscoverSourceDialog extends StatefulWidget {
  const DiscoverSourceDialog({
    super.key,
    required this.t,
    required this.sources,
    required this.selected,
    this.returnScroll,
  });

  final Translate t;
  final ValueListenable<Map<String, String>> sources;
  final String selected;
  final double? returnScroll;

  @override
  State<DiscoverSourceDialog> createState() => _DiscoverSourceDialogState();
}

class _DiscoverSourceDialogState extends State<DiscoverSourceDialog> {
  late final scroll = ScrollController(
    initialScrollOffset: widget.returnScroll ?? 0,
  );

  @override
  void dispose() {
    scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final palette = StudyPalette.of(context);
    final shape = RoundedRectangleBorder(
      borderRadius: BorderRadius.circular(9),
    );
    return AlertDialog(
      insetPadding: const EdgeInsets.all(16),
      backgroundColor: palette.panel,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      title: Text(
        t('discover.filter_sources'),
        style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700),
      ),
      content: SizedBox(
        width: 420,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(context).height * .52,
          ),
          child: ValueListenableBuilder(
            valueListenable: widget.sources,
            builder: (context, sources, _) {
              final selected = sources.containsKey(widget.selected)
                  ? widget.selected
                  : '';
              return ListView(
                controller: scroll,
                shrinkWrap: true,
                children: [
                  for (final item in sources.entries)
                    ListTile(
                      key: ValueKey(item.key),
                      autofocus:
                          widget.returnScroll == null && item.key == selected,
                      shape: shape,
                      selected: item.key == selected,
                      selectedColor: palette.accent,
                      selectedTileColor: palette.tint,
                      title: Text(item.value),
                      trailing: item.key == selected
                          ? const Icon(Icons.check)
                          : null,
                      onTap: () => Navigator.of(context)
                          .pop<DiscoverySourceChoice>((
                            source: item.key,
                            manageScroll: null,
                          )),
                    ),
                ],
              );
            },
          ),
        ),
      ),
      actions: [
        SizedBox(
          width: 420,
          child: Row(
            children: [
              Expanded(
                child: OutlinedButton(
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    foregroundColor: palette.ink,
                    side: BorderSide(color: palette.border),
                    shape: shape,
                  ),
                  onPressed: () => Navigator.of(context).pop(),
                  child: Text(t('common.cancel')),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: FilledButton.tonal(
                  autofocus: widget.returnScroll != null,
                  style: FilledButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    backgroundColor: palette.tint,
                    foregroundColor: palette.accent,
                    shape: shape,
                  ),
                  onPressed: () => Navigator.of(context)
                      .pop<DiscoverySourceChoice>((
                        source: null,
                        manageScroll: scroll.hasClients ? scroll.offset : 0,
                      )),
                  child: Text(t('discover.manage_sources')),
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }
}
