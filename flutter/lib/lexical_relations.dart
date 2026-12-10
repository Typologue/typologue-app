// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;

typedef LexicalRelationSeed = ({
  String? trackId,
  String? source,
  String? entry,
  String? surface,
});

Json relatedDictionaryTarget(String track, Json sense, Json? origin) => {
  'kind': 'dictionary',
  'trackId': track,
  'sense': {'source': sense['source'], 'entry': sense['entry']},
  'surface': sense['headword'],
  'origin': ?origin,
};

class EnglishPronunciations extends StatelessWidget {
  const EnglishPronunciations({super.key, required this.rows, required this.t});

  final List<Json> rows;
  final Translate t;

  @override
  Widget build(BuildContext context) {
    if (rows.isEmpty) return const SizedBox.shrink();
    final source = object(rows.first['evidence']);
    final url = source['url'] as String?;
    final linked = url != null && url.startsWith('https://');
    final palette = StudyPalette.of(context);
    final metadata = TextStyle(color: palette.quiet, fontSize: 12);
    final credit = Text(
      source['edition'] as String,
      style: linked
          ? metadata.copyWith(
              color: palette.accent,
              decoration: TextDecoration.underline,
            )
          : metadata,
    );
    return Card(
      color: palette.panel,
      margin: const EdgeInsets.only(top: 8),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              header: true,
              child: Text(
                t('lexical_relations.pronunciations'),
                style: const TextStyle(
                  fontSize: 16,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            for (final row in rows) ...[
              const SizedBox(height: 6),
              Wrap(
                spacing: 12,
                runSpacing: 3,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text(
                    row['phones'] as String,
                    locale: const Locale('en', 'US'),
                  ),
                  Text(row['evidence']['locator'] as String, style: metadata),
                ],
              ),
            ],
            const SizedBox(height: 6),
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: linked
                  ? Semantics(
                      link: true,
                      child: InkWell(
                        onTap: () => web.window.open(
                          url,
                          '_blank',
                          'noopener,noreferrer',
                        ),
                        child: credit,
                      ),
                    )
                  : credit,
            ),
          ],
        ),
      ),
    );
  }
}

class EnglishDefinitionLinks extends StatelessWidget {
  const EnglishDefinitionLinks({
    super.key,
    required this.rows,
    required this.t,
    required this.indexOffset,
    required this.focusNodeFor,
    required this.onOpen,
  });

  final List<Json> rows;
  final Translate t;
  final int indexOffset;
  final FocusNode? Function(int) focusNodeFor;
  final void Function(Json, int)? onOpen;

  @override
  Widget build(BuildContext context) {
    if (rows.isEmpty) return const SizedBox.shrink();
    final palette = StudyPalette.of(context);
    final metadata = TextStyle(color: palette.quiet, fontSize: 12);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          header: true,
          child: Text(
            t('lexical_relations.english_definitions'),
            style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w600),
          ),
        ),
        for (final (offset, row) in rows.indexed) ...[
          const SizedBox(height: 8),
          Card(
            margin: EdgeInsets.zero,
            color: palette.panel,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                MergeSemantics(
                  child: Semantics(
                    button: true,
                    label: t('a11y.view_item', {'item': row['headword']}),
                    child: ListTile(
                      focusNode: focusNodeFor(indexOffset + offset),
                      title: Text(
                        row['headword'] as String,
                        locale: const Locale('en'),
                        style: const TextStyle(fontWeight: FontWeight.w600),
                      ),
                      subtitle: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            t('review.classification.${row['partOfSpeech']}'),
                            style: metadata,
                          ),
                          Text(
                            row['gloss'] as String,
                            locale: const Locale('en'),
                          ),
                        ],
                      ),
                      trailing: const Icon(Icons.chevron_right),
                      onTap: onOpen == null
                          ? null
                          : () => onOpen!({
                              'kind': 'englishDefinition',
                              'relatedSense': row,
                              'evidence': row['evidence'],
                            }, indexOffset + offset),
                    ),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
                  child: _citation(
                    object(row['evidence']),
                    metadata,
                    palette.accent,
                  ),
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }

  Widget _citation(Json evidence, TextStyle style, Color linkColor) {
    final citation = '${evidence['edition']} \u00b7 ${evidence['locator']}';
    final url = evidence['url'] as String?;
    if (url == null || !url.startsWith('https://')) {
      return Text(citation, style: style);
    }
    return Semantics(
      link: true,
      child: InkWell(
        onTap: () => web.window.open(url, '_blank', 'noopener,noreferrer'),
        child: Text(
          citation,
          style: style.copyWith(
            color: linkColor,
            decoration: TextDecoration.underline,
          ),
        ),
      ),
    );
  }
}

class LexicalRelationsSection extends StatefulWidget {
  const LexicalRelationsSection({
    super.key,
    required this.engine,
    required this.t,
    required this.targetLanguage,
    required this.seed,
    required this.sourceAttribution,
    required this.focusNodeFor,
    required this.onRelatedSense,
    required this.onLoaded,
    this.loaded,
  });

  final Engine engine;
  final Translate t;
  final String targetLanguage;
  final LexicalRelationSeed seed;
  final Widget Function(String, String) sourceAttribution;
  final FocusNode? Function(int) focusNodeFor;
  final void Function(String, Json, int) onRelatedSense;
  final ValueChanged<Json> onLoaded;
  final Json? loaded;

  @override
  State<LexicalRelationsSection> createState() =>
      _LexicalRelationsSectionState();
}

class _LexicalRelationsSectionState extends State<LexicalRelationsSection> {
  Future<Json>? request;

  @override
  void initState() {
    super.initState();
    request = load();
  }

  @override
  void didUpdateWidget(LexicalRelationsSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.engine != oldWidget.engine || widget.seed != oldWidget.seed) {
      request = load();
    }
  }

  Future<Json>? load() {
    if (widget.loaded != null) return null;
    final seed = widget.seed;
    final track = seed.trackId;
    final source = seed.source;
    final entry = seed.entry;
    if (entry == null) return null;
    final supported = track == 'en-zh-CN'
        ? source == 'ecdict' && RegExp(r'^.+:\d{1,12}$').hasMatch(entry) ||
              source == 'wordnet' && entry.isNotEmpty ||
              source == 'unresolved' && seed.surface?.isNotEmpty == true
        : RegExp(r'^\d{1,12}:\d{1,12}$').hasMatch(entry) &&
              (source == 'jmdict' && track == 'ja-en' ||
                  source == 'tomoshi' && track == 'ja-zh-CN' ||
                  source == 'krdict' && track?.startsWith('ko-') == true);
    if (!supported) return null;
    return widget.engine
        .call('listLexicalRelations', {
          'trackId': track,
          'sense': {'source': source, 'entry': entry},
          'surface': ?seed.surface,
        })
        .then((value) {
          final response = object(value);
          if (mounted && seed == widget.seed) widget.onLoaded(response);
          return response;
        });
  }

  Widget relationCard(
    BuildContext context,
    Json link,
    int index,
    String trackId,
    String referenceLanguage,
  ) {
    final sense = link['relatedSense'] as Map?;
    final form = (link['form'] ?? sense?['headword']) as String;
    final reading = (link['reading'] ?? sense?['reading']) as String?;
    final gloss = sense?['gloss'] as String?;
    final evidence = object(link['evidence']);
    final url = evidence['url'] as String?;
    final citation = [
      evidence['edition'],
      evidence['locator'],
    ].whereType<String>().join(' \u00b7 ');
    final metadata = TextStyle(
      color: StudyPalette.of(context).quiet,
      fontSize: 12,
    );
    final locale = Locale(widget.targetLanguage);
    final onTap = sense == null
        ? null
        : () => widget.onRelatedSense(trackId, link, index);
    final heading = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          form,
          locale: locale,
          style: const TextStyle(fontWeight: FontWeight.w600),
        ),
        const SizedBox(height: 5),
        Text(widget.t('lexical_relations.${link['kind']}'), style: metadata),
        if (reading != null && reading.isNotEmpty && reading != form) ...[
          const SizedBox(height: 5),
          Text(reading, locale: locale, style: metadata),
        ],
        if (gloss != null && gloss.isNotEmpty) ...[
          const SizedBox(height: 5),
          Text(gloss, locale: Locale(referenceLanguage.split('-').first)),
        ],
      ],
    );
    return Card(
      margin: EdgeInsets.zero,
      color: StudyPalette.of(context).panel,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (onTap == null)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 13, 16, 0),
              child: heading,
            )
          else
            MergeSemantics(
              child: Semantics(
                button: true,
                label: widget.t('a11y.view_item', {'item': form}),
                child: ListTile(
                  focusNode: widget.focusNodeFor(index),
                  title: heading,
                  trailing: const Icon(Icons.chevron_right),
                  onTap: onTap,
                ),
              ),
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 6, 16, 13),
            child:
                url != null &&
                    (url.startsWith('https://') || url.startsWith('http://'))
                ? InkWell(
                    onTap: () =>
                        web.window.open(url, '_blank', 'noopener,noreferrer'),
                    child: Text(citation, style: metadata),
                  )
                : widget.sourceAttribution(
                    evidence['source'] as String,
                    citation,
                  ),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<Json>(
    future: request,
    builder: (context, snapshot) {
      final data =
          widget.loaded ??
          (snapshot.connectionState == ConnectionState.done
              ? snapshot.data
              : null);
      if (data == null) return const SizedBox.shrink();
      final links = objects(data['links']);
      final pronunciations = objects(data['pronunciations'] ?? const []);
      final definitions = objects(data['englishDefinitions'] ?? const []);
      if (links.isEmpty && definitions.isEmpty) {
        return EnglishPronunciations(rows: pronunciations, t: widget.t);
      }
      final track = data['trackId'] as String;
      final referenceLanguage = data['referenceLanguage'] as String;
      return Padding(
        padding: const EdgeInsets.only(top: 16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (pronunciations.isNotEmpty) ...[
              EnglishPronunciations(rows: pronunciations, t: widget.t),
              const SizedBox(height: 12),
            ],
            if (definitions.isNotEmpty) ...[
              EnglishDefinitionLinks(
                rows: definitions,
                t: widget.t,
                indexOffset: links.length,
                focusNodeFor: widget.focusNodeFor,
                onOpen: (link, index) =>
                    widget.onRelatedSense(track, link, index),
              ),
              if (links.isNotEmpty) const SizedBox(height: 12),
            ],
            if (links.isNotEmpty) ...[
              Semantics(
                header: true,
                child: Text(
                  widget.t('lexical_relations.title'),
                  style: const TextStyle(
                    fontSize: 17,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
              for (final (index, link) in links.indexed)
                if ((link['form'] ?? link['relatedSense']?['headword'])
                    is String) ...[
                  const SizedBox(height: 8),
                  relationCard(context, link, index, track, referenceLanguage),
                ],
            ],
          ],
        ),
      );
    },
  );
}
