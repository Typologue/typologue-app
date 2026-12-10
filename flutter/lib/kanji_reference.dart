// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;

class StudyKanjiReference extends StatefulWidget {
  const StudyKanjiReference({
    required super.key,
    required this.initialData,
    required this.load,
    required this.translate,
  });

  final Json? initialData;
  final Future<Json> Function() load;
  final Translate translate;

  @override
  State<StudyKanjiReference> createState() => _StudyKanjiReferenceState();
}

class _StudyKanjiReferenceState extends State<StudyKanjiReference> {
  late final Future<Json> _response;

  @override
  void initState() {
    super.initState();
    _response = widget.load();
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<Json>(
    future: _response,
    initialData: widget.initialData,
    builder: (context, snapshot) {
      final result = snapshot.data;
      if (result == null) return const SizedBox.shrink();
      final entries = objects(result['entries']);
      if (entries.isEmpty) return const SizedBox.shrink();
      final source = result['source'];
      final palette = StudyPalette.of(context);
      return Padding(
        padding: const EdgeInsets.only(top: 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Divider(color: palette.border),
            Wrap(
              spacing: 12,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Semantics(
                  header: true,
                  child: Text(
                    widget.translate('practice.kanji_reference'),
                    style: const TextStyle(fontWeight: FontWeight.w700),
                  ),
                ),
                if (source != null) _credit(object(source), palette),
              ],
            ),
            for (final entry in entries) ...[
              const SizedBox(height: 6),
              _entry(entry, palette),
            ],
          ],
        ),
      );
    },
  );

  Widget _credit(Json source, StudyPalette palette) {
    final url = source['url'] as String?;
    final target = url == null ? null : Uri.tryParse(url);
    final caption = '${source['name']} ${source['edition']}';
    if (target == null || target.scheme != 'https' || target.host.isEmpty) {
      return Text(
        caption,
        style: TextStyle(fontSize: 12, color: palette.quiet),
      );
    }
    return Semantics(
      link: true,
      child: InkWell(
        onTap: () =>
            web.window.open(target.toString(), '_blank', 'noopener,noreferrer'),
        child: Text(
          caption,
          style: TextStyle(
            fontSize: 12,
            color: palette.accent,
            decoration: TextDecoration.underline,
          ),
        ),
      ),
    );
  }

  Widget _entry(Json entry, StudyPalette palette) {
    final facts = [
      ('practice.kanji_on', entry['onReadings'] as List, const Locale('ja')),
      ('practice.kanji_kun', entry['kunReadings'] as List, const Locale('ja')),
      (
        'practice.kanji_names',
        entry['nameReadings'] as List,
        const Locale('ja'),
      ),
      (
        'practice.kanji_english_meanings',
        entry['meanings'] as List,
        const Locale('en'),
      ),
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 8,
          runSpacing: 2,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Text(
              entry['character'] as String,
              locale: const Locale('ja'),
              style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w700),
            ),
            Text(
              widget.translate('practice.kanji_strokes', {
                'count': entry['strokeCount'] as int,
              }),
              style: TextStyle(color: palette.quiet),
            ),
          ],
        ),
        for (final (label, values, locale) in facts)
          if (values.isNotEmpty)
            Wrap(
              spacing: 8,
              runSpacing: 2,
              children: [
                Text(
                  widget.translate(label),
                  style: TextStyle(color: palette.quiet),
                ),
                for (final value in values.cast<String>())
                  Text(value, locale: locale),
              ],
            ),
      ],
    );
  }
}
