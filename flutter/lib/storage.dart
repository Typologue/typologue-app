import 'dart:async';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'analysis_cache.dart';
import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;
import 'resource_details.dart';
import 'resource_releases.dart';

enum StoragePage { overview, cache, detail, rebuild }

typedef StorageRoute = ({StoragePage page, String? entry});

const categories = [
  ('languagePack', 'resources.language_packs', Color(0xff5545be)),
  ('languageModel', 'storage.language_models', Color(0xff176a7b)),
  ('translationModel', 'storage.translation_models', Color(0xff2c7d4f)),
  ('voicePack', 'resources.voices', Color(0xffae611d)),
  ('articleCache', 'storage.cache.title', Color(0xff9e4876)),
  ('otherLocalData', 'storage.other_local_data', Color(0xff697184)),
];

(int, String, int) _byteScale(int bytes) => switch (bytes) {
  >= 1000000000 => (1000000000, 'GB', 2),
  >= 1000000 => (1000000, 'MB', 1),
  >= 1000 => (1000, 'KB', 1),
  _ => (1, 'B', 0),
};

String formatBytes(int bytes) {
  final (divisor, unit, digits) = _byteScale(bytes);
  final value = (bytes / divisor).toStringAsFixed(digits);
  final displayed = digits == 0
      ? value
      : value.replaceFirst(RegExp(r'\.?0+$'), '');
  return '$displayed $unit';
}

Map<String, Object> byteRange(int min, int max) {
  final (divisor, unit, digits) = _byteScale(max);
  final increment = divisor ~/ [1, 10, 100][digits];
  num display(int bytes) =>
      bytes % divisor == 0 ? bytes ~/ divisor : bytes / divisor;
  return {
    'unit': unit,
    'min': display((min ~/ increment) * increment),
    'max': display(((max + increment - 1) ~/ increment) * increment),
  };
}

class StorageScreen extends StatelessWidget {
  const StorageScreen({
    super.key,
    required this.t,
    required this.compact,
    required this.snapshot,
    required this.loadFailed,
    required this.route,
    required this.onBack,
    required this.onOpen,
    required this.onReleaseRemoved,
    required this.backFocus,
    required this.focusFor,
    required this.importFocus,
    required this.focusRecommendation,
    required this.engine,
    required this.onRefresh,
    required this.onActivateRelease,
    required this.references,
    required this.canRebuild,
    required this.languageName,
    this.attribution,
    this.onImport,
    this.onImportRecommendation,
    this.onImportModel,
    this.onImportTranslation,
    this.onImportSpeech,
    this.resourceBackFocus,
  });

  final Translate t;
  final bool compact;
  final Json? snapshot;
  final bool loadFailed;
  final StorageRoute? route;
  final VoidCallback onBack;
  final ValueChanged<StorageRoute> onOpen;
  final Future<void> Function(Json, bool) onReleaseRemoved;
  final FocusNode backFocus;
  final FocusNode? Function(StorageRoute) focusFor;
  final FocusNode importFocus;
  final FocusNode? Function(String) focusRecommendation;
  final Engine engine;
  final Future<void> Function() onRefresh;
  final Future<void> Function() onActivateRelease;
  final List<String> Function(String) references;
  final bool canRebuild;
  final String Function(String) languageName;
  final Widget? attribution;
  final ValueChanged<String?>? onImport;
  final ValueChanged<String>? onImportRecommendation;
  final VoidCallback? onImportModel;
  final ValueChanged<String>? onImportTranslation;
  final ValueChanged<String>? onImportSpeech;
  final FocusNode? resourceBackFocus;

  String name(Json entry) {
    final release = entry['modelRelease'] ?? entry['release'];
    if (entry['packLanguage'] case final String language) {
      return t('resources.release_name', {
        'name': packName(
          language,
          packKind: release['packKind'] as String?,
        ),
        'revision': release['revision'] as int,
      });
    }
    return release == null
        ? entry['title'] as String? ?? t(entry['labelKey'] as String)
        : releaseName(object(release), t);
  }

  String packName(String language, {String? packKind}) => t(
    packKind == 'corpus'
        ? 'resources.name.corpus_pack'
        : 'resources.name.language_pack',
    {'language': languageName(language)},
  );

  Widget releaseDetails(Json entry, VoidCallback? update) =>
      ResourceReleaseDetails(
        key: ValueKey(entry['id']),
        entry: entry,
        title: name(entry),
        engine: engine,
        t: t,
        size: formatBytes,
        languageName: languageName,
        refresh: onRefresh,
        activate: onActivateRelease,
        onRemoved: (reclaimed) => onReleaseRemoved(entry, reclaimed),
        onUpdate: update,
        updateFocus: importFocus,
      );

  String itemSize(Json entry) {
    if (entry['details']?['kind'] == 'translation') {
      return t('resources.shared_model');
    }
    final bytes = entry['sizeBytes'] as int;
    final display = formatBytes(bytes);
    return entry['sizeBasis'] == 'estimated' && bytes > 0
        ? t('storage.size.estimated', {'size': display})
        : display;
  }

  Future<void> clean(BuildContext context, String tier, Json? entry) async {
    final applied = await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      barrierColor: StudyPalette.of(context).scrim,
      builder: (_) => CacheCleanupDialog(
        engine: engine,
        t: t,
        title: entry == null ? t('storage.cache.all_articles') : name(entry),
        tier: tier,
        size: formatBytes,
        articleId: (entry?['id'] as String?)?.substring(8),
      ),
    );
    if (applied == true) await onRefresh();
  }

  Widget cacheActions(BuildContext context, [Json? entry]) {
    final palette = StudyPalette.of(context);
    const minimumSize = Size(0, 44);
    final trim = OutlinedButton(
      style: OutlinedButton.styleFrom(minimumSize: minimumSize),
      onPressed: () => clean(context, 'slim', entry),
      child: Text(t('storage.cache.trim')),
    );
    final clear = OutlinedButton(
      style: OutlinedButton.styleFrom(
        minimumSize: minimumSize,
        foregroundColor: palette.error,
        backgroundColor: palette.errorSubtle,
        side: BorderSide(color: palette.errorSubtle),
      ),
      onPressed: () => clean(context, 'clear', entry),
      child: Text(t('storage.cache.clear_analysis')),
    );
    final pair = Row(
      children: [
        Expanded(child: trim),
        const SizedBox(width: 8),
        Expanded(child: clear),
      ],
    );
    if (entry == null) {
      return compact
          ? pair
          : Align(
              alignment: Alignment.centerRight,
              child: Wrap(spacing: 8, runSpacing: 6, children: [trim, clear]),
            );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        pair,
        const SizedBox(height: 8),
        FilledButton.tonal(
          style: FilledButton.styleFrom(minimumSize: minimumSize),
          onPressed: canRebuild
              ? () => onOpen((
                  page: StoragePage.rebuild,
                  entry: entry['id'] as String,
                ))
              : null,
          focusNode: focusFor((
            page: StoragePage.rebuild,
            entry: entry['id'] as String,
          )),
          child: Text(t('storage.cache.reanalyze')),
        ),
      ],
    );
  }

  Widget articleCacheCards(
    BuildContext context,
    List<Json> articles,
    int total,
  ) {
    final palette = StudyPalette.of(context);
    final totalSize = formatBytes(total);
    final estimate = articles.any(
      (article) => article['sizeBasis'] == 'estimated',
    );
    final bold = const TextStyle(fontWeight: FontWeight.w600);
    Widget surface(Widget child) => Card(
      margin: EdgeInsets.zero,
      color: palette.panel,
      elevation: 0,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: child,
    );
    Widget pair(
      String label,
      String value, {
      bool heading = false,
      bool summary = false,
    }) => Semantics(
      container: true,
      excludeSemantics: true,
      header: heading,
      label: '$label $value',
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          Expanded(child: Text(label, style: heading ? bold : null)),
          const SizedBox(width: 8),
          Text(value, style: summary ? bold.copyWith(fontSize: 23) : bold),
        ],
      ),
    );

    Widget articleCard(Json article) {
      final id = article['id'] as String;
      final detail = (page: StoragePage.detail, entry: id);
      final title = name(article);
      return Semantics(
        identifier: 'article-cache-card:$id',
        container: true,
        explicitChildNodes: true,
        child: surface(
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 14, 16, 7),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                pair(title, itemSize(article), heading: true),
                const Divider(height: 18),
                for (final part in objects(article['children'] ?? const []))
                  Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: pair(name(part), itemSize(part)),
                  ),
                Align(
                  alignment: Alignment.centerLeft,
                  child: TextButton.icon(
                    focusNode: focusFor(detail),
                    onPressed: () => onOpen(detail),
                    iconAlignment: IconAlignment.end,
                    icon: const Icon(Icons.chevron_right, size: 18),
                    label: Text(
                      t('common.manage'),
                      semanticsLabel: t('storage.manage_named', {
                        'name': title,
                      }),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        surface(
          Padding(
            padding: const EdgeInsets.all(16),
            child: pair(
              t('storage.cache.usage'),
              estimate
                  ? t('storage.size.estimated', {'size': totalSize})
                  : totalSize,
              heading: true,
              summary: true,
            ),
          ),
        ),
        const SizedBox(height: 12),
        if (articles.isEmpty)
          surface(
            Padding(
              padding: const EdgeInsets.all(14),
              child: Text(t('storage.empty')),
            ),
          )
        else
          LayoutBuilder(
            builder: (context, constraints) {
              const gap = 16.0;
              final width = compact
                  ? constraints.maxWidth
                  : (constraints.maxWidth - gap) / 2;
              return Wrap(
                spacing: gap,
                runSpacing: 12,
                children: [
                  for (final article in articles)
                    SizedBox(
                      key: ValueKey(article['id']),
                      width: width,
                      child: articleCard(article),
                    ),
                ],
              );
            },
          ),
      ],
    );
  }

  bool viewOnly(Json entry) =>
      entry['details']?['kind'] == 'systemSpeech' ||
      (entry['details']?['kind'] == 'dedicatedTranslation' &&
          entry['modelRelease'] == null);

  Widget rows(
    List<Json> entries, {
    required bool manage,
    bool breakdown = false,
  }) => Card(
    margin: EdgeInsets.zero,
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 14),
      child: Column(
        children: [
          for (final (index, entry) in entries.indexed) ...[
            if (index > 0) const Divider(height: 1),
            Padding(
              key: ValueKey(entry['id']),
              padding: const EdgeInsets.symmetric(vertical: 12),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.center,
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          name(entry),
                          style: const TextStyle(fontWeight: FontWeight.w600),
                        ),
                        if (!breakdown || entry['protectedBytes'] != null)
                          const SizedBox(height: 4),
                        if (entry['details']?['kind'] == 'systemSpeech')
                          Text(entry['details']['provider'] as String),
                        if (entry['details']?['kind'] == 'dedicatedTranslation')
                          Text(entry['details']['runtime'] as String),
                        if (!breakdown)
                          Text(
                            route == null && (entry['sizeBytes'] as int) > 0
                                ? t('resources.size.occupied', {
                                    'size': itemSize(entry),
                                  })
                                : itemSize(entry),
                          ),
                        if (entry['protectedBytes'] case final int bytes
                            when bytes > 0)
                          Text(
                            bytes == entry['sizeBytes']
                                ? t('storage.cache.kept_for_study')
                                : t('storage.cache.kept_size', {
                                    'size': t('storage.size.estimated', {
                                      'size': formatBytes(bytes),
                                    }),
                                  }),
                          ),
                        if ((entry['modelRelease'] ?? entry['release'])
                            case final Map release)
                          Text(releaseLabels(object(release), t)),
                        if (entry['details']?['kind'] == 'recordings')
                          Text(
                            t('resources.release_name', {
                              'name': entry['details']['packId'] as String,
                              'revision': entry['details']['revision'] as int,
                            }),
                          ),
                      ],
                    ),
                  ),
                  if (breakdown) ...[
                    const SizedBox(width: 8),
                    Text(itemSize(entry), textAlign: TextAlign.end),
                  ],
                  if (manage) ...[
                    const SizedBox(width: 8),
                    Column(
                      crossAxisAlignment: CrossAxisAlignment.end,
                      children: [
                        if (route == null) ...[
                          Builder(
                            builder: (context) {
                              final color = StudyPalette.of(context).success;
                              return Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  if (!viewOnly(entry)) ...[
                                    Icon(
                                      Icons.check_circle,
                                      size: 14,
                                      color: color,
                                    ),
                                    const SizedBox(width: 4),
                                  ],
                                  Text(
                                    t(
                                      viewOnly(entry)
                                          ? 'resources.available'
                                          : 'resources.installed',
                                    ),
                                    style: TextStyle(color: color),
                                  ),
                                ],
                              );
                            },
                          ),
                          const SizedBox(height: 8),
                        ],
                        Tooltip(
                          message: t(
                            viewOnly(entry)
                                ? 'storage.view_named'
                                : 'storage.manage_named',
                            {'name': name(entry)},
                          ),
                          excludeFromSemantics: true,
                          child: OutlinedButton(
                            focusNode: focusFor((
                              page: StoragePage.detail,
                              entry: entry['id'] as String,
                            )),
                            onPressed: () => onOpen((
                              page: StoragePage.detail,
                              entry: entry['id'] as String,
                            )),
                            style: OutlinedButton.styleFrom(
                              minimumSize: const Size(64, 32),
                              visualDensity: VisualDensity.standard,
                              tapTargetSize: MaterialTapTargetSize.padded,
                            ),
                            child: Semantics(
                              label: t(
                                viewOnly(entry)
                                    ? 'storage.view_named'
                                    : 'storage.manage_named',
                                {'name': name(entry)},
                              ),
                              excludeSemantics: true,
                              child: Text(
                                t(
                                  viewOnly(entry)
                                      ? 'common.view'
                                      : 'common.manage',
                                ),
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ],
                ],
              ),
            ),
          ],
        ],
      ),
    ),
  );

  Widget overviewRow(Json entry, StudyPalette palette) {
    final target = (page: StoragePage.detail, entry: entry['id'] as String?);
    final amount = itemSize(entry);
    final label = entry['category'] == 'otherLocalData'
        ? t('storage.view_other_local_data')
        : t('storage.view_named', {'name': name(entry)});
    final color = categories
        .firstWhere((category) => category.$1 == entry['category'])
        .$3;
    return TextButton(
      key: ValueKey(entry['id']),
      style: TextButton.styleFrom(
        foregroundColor: palette.ink,
        minimumSize: const Size(0, 50),
        padding: const EdgeInsets.symmetric(vertical: 8),
        visualDensity: VisualDensity.standard,
      ),
      focusNode: focusFor(target),
      onPressed: () => onOpen(target),
      child: Semantics(
        label: '$label, $amount',
        excludeSemantics: true,
        child: Row(
          children: [
            SizedBox.square(
              dimension: 8,
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: color,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                name(entry),
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
            ),
            const SizedBox(width: 8),
            ConstrainedBox(
              constraints: BoxConstraints(maxWidth: compact ? 126 : 146),
              child: Text(
                amount,
                textAlign: TextAlign.end,
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
            ),
            const SizedBox(width: 8),
            Icon(Icons.chevron_right, size: 16, color: palette.quiet),
          ],
        ),
      ),
    );
  }

  Widget overviewRows(List<Json> entries, StudyPalette palette) => Card(
    margin: EdgeInsets.zero,
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 14),
      child: Column(
        children: [
          for (final (index, entry) in entries.indexed) ...[
            if (index > 0) const Divider(height: 1),
            overviewRow(entry, palette),
          ],
        ],
      ),
    ),
  );

  Widget group(
    String key,
    List<Json> entries, {
    StudyPalette? overview,
    Widget? action,
  }) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      ConstrainedBox(
        constraints: BoxConstraints(
          minHeight: overview != null && !compact ? 36 : 0,
        ),
        child: Row(
          children: [
            Expanded(
              child: Text(
                t(key),
                style: const TextStyle(
                  fontSize: 17,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            if (action != null) action,
          ],
        ),
      ),
      const SizedBox(height: 8),
      if (entries.isEmpty)
        Card(
          margin: EdgeInsets.zero,
          child: Padding(
            padding: const EdgeInsets.all(14),
            child: Text(t('storage.empty')),
          ),
        )
      else if (overview != null)
        overviewRows(entries, overview)
      else
        rows(entries, manage: true),
    ],
  );

  Widget columns(Widget left, Widget right) => compact
      ? Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [left, const SizedBox(height: 14), right],
        )
      : Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(child: left),
            const SizedBox(width: 16),
            Expanded(child: right),
          ],
        );

  Widget catalogGroup(String label, List<Widget> cards) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(
        t(label),
        style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w600),
      ),
      const SizedBox(height: 8),
      if (cards.isEmpty)
        Card(
          margin: EdgeInsets.zero,
          child: Padding(
            padding: const EdgeInsets.all(14),
            child: Text(t('storage.empty')),
          ),
        )
      else
        for (final (index, card) in cards.indexed) ...[
          if (index > 0) const SizedBox(height: 10),
          card,
        ],
    ],
  );

  Widget storageEntryButton({bool details = false}) => OutlinedButton(
    focusNode: focusFor((page: StoragePage.overview, entry: null)),
    onPressed: () => onOpen((page: StoragePage.overview, entry: null)),
    child: details
        ? Semantics(
            label: t('storage.open_details'),
            excludeSemantics: true,
            child: Text(t('storage.view_details')),
          )
        : Text(t('storage.title')),
  );

  Widget totals(BuildContext context, Json data) {
    final categoryBytes = object(data['categories']);
    final total = data['totalBytes'] as int;
    final labelStyle = Theme.of(context).textTheme.titleMedium;
    return Card(
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Wrap(
              spacing: 10,
              runSpacing: 5,
              alignment: WrapAlignment.spaceBetween,
              children: [
                Text(t('storage.used_by_app'), style: labelStyle),
                Text(
                  formatBytes(total),
                  style: Theme.of(context).textTheme.headlineSmall,
                ),
              ],
            ),
            const SizedBox(height: 12),
            ClipRRect(
              borderRadius: BorderRadius.circular(6),
              child: LayoutBuilder(
                builder: (context, limits) => Row(
                  children: [
                    for (final (id, _, color) in categories)
                      if ((categoryBytes[id] as int) > 0)
                        SizedBox(
                          width:
                              limits.maxWidth *
                              (categoryBytes[id] as int) /
                              total,
                          height: 13,
                          child: ColoredBox(color: color),
                        ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 12),
            LayoutBuilder(
              builder: (context, limits) {
                final columns = compact
                    ? 1
                    : limits.maxWidth > 680
                    ? 3
                    : 2;
                return Wrap(
                  spacing: 14,
                  runSpacing: 7,
                  children: [
                    for (final (id, key, color) in categories)
                      SizedBox(
                        width: (limits.maxWidth - 14 * (columns - 1)) / columns,
                        child: Row(
                          children: [
                            DecoratedBox(
                              decoration: BoxDecoration(
                                color: color,
                                shape: BoxShape.circle,
                              ),
                              child: const SizedBox.square(dimension: 10),
                            ),
                            const SizedBox(width: 8),
                            Expanded(child: Text(t(key))),
                            const SizedBox(width: 8),
                            Text(formatBytes(categoryBytes[id] as int)),
                          ],
                        ),
                      ),
                  ],
                );
              },
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = StudyPalette.of(context);
    final data = snapshot;
    final view = route?.page;
    final entries = data == null ? <Json>[] : objects(data['entries']);
    final entry = entries
        .where((item) => item['id'] == route?.entry)
        .firstOrNull;
    final heading = view == StoragePage.rebuild
        ? t('storage.cache.reanalyze')
        : entry?['category'] == 'articleCache'
        ? t('storage.cache.manage_articles')
        : entry != null
        ? name(entry)
        : t(switch (view) {
            StoragePage.cache => 'storage.cache.title',
            null => 'resources.title',
            _ => 'storage.title',
          });
    final installed = entries
        .where(
          (item) =>
              !['articleCache', 'otherLocalData'].contains(item['category']),
        )
        .toList();
    final articles = entries
        .where((item) => item['category'] == 'articleCache')
        .toList();
    final details = entry?['details'];
    final direction = details?['direction'] as String?;
    final voice = details?['kind'] == 'neuralSpeech'
        ? details['language'] as String
        : null;
    final canManageModel = voice != null
        ? onImportSpeech != null
        : direction != null
        ? onImportTranslation != null
        : onImportModel != null;
    final importAction = entry?['category'] == 'languageModel'
        ? onImportModel
        : direction != null && onImportTranslation != null
        ? () => onImportTranslation!(direction)
        : voice != null && onImportSpeech != null
        ? () => onImportSpeech!(voice)
        : onImport != null &&
              (route == null || entry?['category'] == 'languagePack')
        ? () => onImport!(entry?['release']?['packId'] as String?)
        : null;
    final title = Text(
      heading,
      style: Theme.of(context).textTheme.headlineSmall,
    );
    final back = IconButton(
      onPressed: onBack,
      focusNode: route == null ? resourceBackFocus : backFocus,
      tooltip: t('common.back'),
      icon: const Icon(Icons.arrow_back),
    );
    final import = route != null || importAction == null
        ? null
        : FilledButton(
            focusNode: importFocus,
            onPressed: importAction,
            style: FilledButton.styleFrom(
              minimumSize: const Size(0, 44),
              visualDensity: VisualDensity.standard,
            ),
            child: Text(t('resource_import.title')),
          );
    final content = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (route == null && !compact)
          Row(
            children: [
              if (resourceBackFocus != null) back,
              Expanded(child: title),
              if (data == null) storageEntryButton(),
              if (import != null) ...[const SizedBox(width: 8), import],
            ],
          )
        else if (route == null)
          Wrap(
            alignment: WrapAlignment.spaceBetween,
            crossAxisAlignment: WrapCrossAlignment.center,
            spacing: 8,
            runSpacing: 6,
            children: [
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (resourceBackFocus != null) back,
                  Flexible(child: title),
                ],
              ),
              Wrap(
                spacing: 8,
                runSpacing: 6,
                children: [storageEntryButton(), if (import != null) import],
              ),
            ],
          )
        else
          Row(
            children: [
              back,
              Expanded(child: title),
            ],
          ),
        const SizedBox(height: 18),
        if (loadFailed)
          Padding(
            padding: const EdgeInsets.only(bottom: 16),
            child: Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 12,
              runSpacing: 8,
              children: [
                Semantics(
                  liveRegion: true,
                  child: Text(t('storage.load_failed')),
                ),
                OutlinedButton(
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                  ),
                  onPressed: onRefresh,
                  child: Text(t('common.retry')),
                ),
              ],
            ),
          ),
        if (data == null)
          const SizedBox.shrink()
        else if (route?.entry != null && entry == null)
          Semantics(
            liveRegion: true,
            child: Text(t('storage.entry_unavailable')),
          )
        else if (view == StoragePage.rebuild && entry != null)
          CacheRebuildPanel(
            key: ValueKey(entry['id']),
            engine: engine,
            t: t,
            title: name(entry),
            articleId: (entry['id'] as String).substring(8),
            references: references,
            onClose: onBack,
          )
        else if (entry?['release'] != null)
          releaseDetails(entry!, importAction)
        else if (entry?['details'] != null)
          ResourceDetails(
            key: ValueKey(entry!['id']),
            entry: entry,
            engine: engine,
            t: t,
            size: formatBytes,
            languageName: languageName,
            openEntry: (id) => onOpen((page: StoragePage.detail, entry: id)),
            linkedEntryFocus: (id) =>
                focusFor((page: StoragePage.detail, entry: id)),
            management: entry['modelRelease'] != null && canManageModel
                ? releaseDetails(entry, importAction)
                : null,
            onUpdate: importAction,
            updateFocus: importFocus,
          )
        else if (entry != null && entry['category'] == 'articleCache')
          Align(
            alignment: Alignment.topLeft,
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 736),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Card(
                    margin: EdgeInsets.zero,
                    child: Padding(
                      padding: const EdgeInsets.all(16),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Text(
                            name(entry),
                            style: Theme.of(context).textTheme.titleMedium,
                          ),
                          const SizedBox(height: 8),
                          Wrap(
                            alignment: WrapAlignment.spaceBetween,
                            crossAxisAlignment: WrapCrossAlignment.center,
                            spacing: 8,
                            children: [
                              Text(t('storage.cache.usage')),
                              Text(
                                itemSize(entry),
                                style: Theme.of(context).textTheme.titleLarge,
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 12),
                  rows(
                    objects(entry['children']),
                    manage: false,
                    breakdown: true,
                  ),
                  const SizedBox(height: 12),
                  cacheActions(context, entry),
                ],
              ),
            ),
          )
        else if (entry != null)
          Align(
            alignment: Alignment.topLeft,
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 736),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Card(
                    margin: EdgeInsets.zero,
                    child: Padding(
                      padding: const EdgeInsets.all(16),
                      child: Wrap(
                        alignment: WrapAlignment.spaceBetween,
                        crossAxisAlignment: WrapCrossAlignment.center,
                        spacing: 8,
                        children: [
                          Text(
                            t('storage.local_usage'),
                            style: Theme.of(context).textTheme.titleMedium,
                          ),
                          Text(
                            itemSize(entry),
                            style: Theme.of(context).textTheme.titleLarge,
                          ),
                        ],
                      ),
                    ),
                  ),
                  if (entry['children'] != null) ...[
                    const SizedBox(height: 12),
                    rows(
                      objects(entry['children']),
                      manage: false,
                      breakdown: true,
                    ),
                  ],
                ],
              ),
            ),
          )
        else if (view == StoragePage.cache) ...[
          articleCacheCards(
            context,
            articles,
            data['categories']['articleCache'] as int,
          ),
          const SizedBox(height: 12),
          cacheActions(context),
        ] else if (view == StoragePage.overview) ...[
          totals(context, data),
          const SizedBox(height: 14),
          columns(
            group('storage.installed_resources', installed, overview: palette),
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                group(
                  'storage.cache.title',
                  articles,
                  overview: palette,
                  action: OutlinedButton(
                    focusNode: focusFor((page: StoragePage.cache, entry: null)),
                    onPressed: () =>
                        onOpen((page: StoragePage.cache, entry: null)),
                    child: Semantics(
                      label: t('storage.cache.manage_articles'),
                      excludeSemantics: true,
                      child: Text(t('common.manage')),
                    ),
                  ),
                ),
                if (entries.where((item) => item['id'] == 'other').firstOrNull
                    case final other?) ...[
                  const SizedBox(height: 10),
                  overviewRows([other], palette),
                ],
              ],
            ),
          ),
        ] else
          columns(
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                catalogGroup('resources.language_packs', [
                  if (installed
                      .where((item) => item['category'] == 'languagePack')
                      .isEmpty)
                    Card(
                      margin: EdgeInsets.zero,
                      child: Padding(
                        padding: const EdgeInsets.all(16),
                        child: Text(t('resources.no_packs_loaded')),
                      ),
                    )
                  else
                    for (final item in installed.where(
                      (item) => item['category'] == 'languagePack',
                    ))
                      KeyedSubtree(
                        key: ValueKey(item['id']),
                        child: rows([item], manage: true),
                      ),
                ]),
                if (!compact) ...[
                  const SizedBox(height: 14),
                  Card(
                    margin: EdgeInsets.zero,
                    child: Padding(
                      padding: const EdgeInsets.all(16),
                      child: Wrap(
                        alignment: WrapAlignment.spaceBetween,
                        crossAxisAlignment: WrapCrossAlignment.center,
                        spacing: 12,
                        runSpacing: 8,
                        children: [
                          Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(t('storage.title')),
                              Text(
                                formatBytes(data['totalBytes'] as int),
                                style: Theme.of(context).textTheme.titleLarge,
                              ),
                            ],
                          ),
                          storageEntryButton(details: true),
                        ],
                      ),
                    ),
                  ),
                ],
              ],
            ),
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                catalogGroup('resources.models_and_voices', [
                  for (final item in installed.where(
                    (item) => item['category'] != 'languagePack',
                  ))
                    KeyedSubtree(
                      key: ValueKey(item['id']),
                      child: rows([item], manage: true),
                    ),
                ]),
                const SizedBox(height: 16),
                _ModelHubPanel(
                  t: t,
                  engine: engine,
                  installedTitles: {
                    for (final item in installed.where(
                      (item) => item['category'] != 'languagePack',
                    ))
                      if (item['title'] case final String title) title,
                  },
                  onCompleted: onRefresh,
                ),
              ],
            ),
          ),
        if (route == null && attribution != null) ...[
          const SizedBox(height: 16),
          attribution!,
        ],
      ],
    );
    return route == null
        ? FocusTraversalGroup(
            policy: WidgetOrderTraversalPolicy(),
            child: content,
          )
        : content;
  }
}

class _ModelHubPanel extends StatefulWidget {
  const _ModelHubPanel({
    required this.t,
    required this.engine,
    required this.installedTitles,
    required this.onCompleted,
  });

  final Translate t;
  final Engine engine;
  final Set<String> installedTitles;
  final Future<void> Function() onCompleted;

  @override
  State<_ModelHubPanel> createState() => _ModelHubPanelState();
}

class _ModelHubPanelState extends State<_ModelHubPanel> {
  Json? catalog;
  Json? activeDownload;
  String source = 'huggingface';
  String? error;
  Timer? pollTimer;

  @override
  void initState() {
    super.initState();
    unawaited(_loadCatalog());
  }

  @override
  void dispose() {
    pollTimer?.cancel();
    super.dispose();
  }

  Future<void> _loadCatalog() async {
    try {
      final result = object(await widget.engine.call('listModelHubCatalog'));
      if (!mounted) return;
      final dl = result['activeDownload'];
      setState(() {
        catalog = result;
        activeDownload = dl is Map ? object(dl) : null;
      });
      final stage = activeDownload?['stage'] as String?;
      if (stage == 'downloading' || stage == 'verifying') {
        _schedulePoll();
      }
    } catch (_) {}
  }

  void _schedulePoll() {
    pollTimer?.cancel();
    pollTimer = Timer(const Duration(milliseconds: 500), () async {
      try {
        final raw = await widget.engine.call('getModelDownloadStatus');
        if (!mounted) return;
        final status = raw is Map ? object(raw) : null;
        setState(() => activeDownload = status);
        final stage = status?['stage'] as String?;
        if (stage == 'downloading' || stage == 'verifying') {
          _schedulePoll();
        } else if (stage == 'completed') {
          await widget.onCompleted();
        }
      } catch (_) {}
    });
  }

  Future<void> _start(String modelId) async {
    setState(() => error = null);
    try {
      final raw = await widget.engine.call('startModelDownload', {
        'modelId': modelId,
        'source': source,
      });
      if (!mounted) return;
      setState(() => activeDownload = object(raw));
      _schedulePoll();
    } catch (failure) {
      if (mounted) setState(() => error = '$failure');
    }
  }

  Future<void> _cancel() async {
    pollTimer?.cancel();
    try {
      final raw = await widget.engine.call('cancelModelDownload');
      if (!mounted) return;
      setState(() => activeDownload = raw is Map ? object(raw) : null);
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    final data = catalog;
    if (data == null) return const SizedBox.shrink();
    final models = objects(data['models'] ?? const []);
    if (models.isEmpty) return const SizedBox.shrink();
    final sources = (data['sources'] as List?)?.cast<String>() ?? const [];
    final canDownload = data['canDownload'] == true;
    final runnerReady = data['runnerConfigured'] == true;
    final t = widget.t;
    final palette = StudyPalette.of(context);
    final dl = activeDownload;
    final stage = dl?['stage'] as String?;
    final running = stage == 'downloading' || stage == 'verifying';
    final downloadedBytes = (dl?['downloadedBytes'] as int?) ?? 0;
    final totalBytes = (dl?['totalBytes'] as int?) ?? 0;
    final fraction = totalBytes > 0
        ? (downloadedBytes / totalBytes).clamp(0.0, 1.0)
        : null;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 8,
          runSpacing: 6,
          children: [
            Text(
              t('resources.hub.title'),
              style: Theme.of(context).textTheme.titleMedium,
            ),
            Wrap(
              spacing: 6,
              children: [
                for (final src in sources)
                  ChoiceChip(
                    label: Text(t('resources.hub.source_$src')),
                    selected: source == src,
                    onSelected: running
                        ? null
                        : (_) => setState(() => source = src),
                  ),
              ],
            ),
          ],
        ),
        const SizedBox(height: 10),
        if (error != null) ...[
          Card(
            margin: EdgeInsets.zero,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Text(error!, style: TextStyle(color: palette.error)),
            ),
          ),
          const SizedBox(height: 10),
        ],
        if (dl != null) ...[
          Card(
            margin: EdgeInsets.zero,
            child: Padding(
              padding: const EdgeInsets.all(14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Flexible(
                        child: Text(
                          dl['title'] as String? ?? '',
                          style: const TextStyle(fontWeight: FontWeight.w600),
                        ),
                      ),
                      Text(switch (stage) {
                        'downloading' =>
                          '${t('resources.hub.downloading')} ${formatBytes(downloadedBytes)}${totalBytes > 0 ? ' / ${formatBytes(totalBytes)}' : ''}',
                        'verifying' => t('resources.hub.verifying'),
                        'completed' => t('resources.hub.completed'),
                        'failed' =>
                          '${t('resources.hub.failed')}${dl['error'] != null ? ': ${dl['error']}' : ''}',
                        _ => t('common.cancel'),
                      }),
                    ],
                  ),
                  if (running) ...[
                    const SizedBox(height: 8),
                    LinearProgressIndicator(value: fraction),
                    const SizedBox(height: 8),
                    Align(
                      alignment: Alignment.centerRight,
                      child: OutlinedButton(
                        onPressed: _cancel,
                        child: Text(t('common.cancel')),
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
          const SizedBox(height: 10),
        ],
        for (final model in models) ...[
          Card(
            margin: EdgeInsets.zero,
            child: Padding(
              padding: const EdgeInsets.all(14),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          model['title'] as String,
                          style: const TextStyle(fontWeight: FontWeight.w600),
                        ),
                        Text(t(model['descriptionKey'] as String)),
                        Text(
                          t('resources.size.published', {
                            'size': formatBytes(model['sizeBytes'] as int),
                          }),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 10),
                  if (widget.installedTitles.contains(model['title']))
                    Padding(
                      padding: const EdgeInsets.only(right: 8),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Icon(
                            Icons.check_circle,
                            size: 14,
                            color: palette.success,
                          ),
                          const SizedBox(width: 4),
                          Text(
                            t('resources.installed'),
                            style: TextStyle(color: palette.success),
                          ),
                        ],
                      ),
                    ),
                  if (canDownload)
                    FilledButton.tonal(
                      onPressed: running
                          ? null
                          : () => _start(model['id'] as String),
                      child: Text(
                        t(
                          running && dl?['modelId'] == model['id']
                              ? 'resources.hub.downloading'
                              : 'resources.hub.download',
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 10),
        ],
        Text(
          t(
            runnerReady
                ? 'resources.hub.runner_ready'
                : 'resources.hub.runner_missing',
          ),
          style: TextStyle(fontSize: 12.5, color: palette.quiet),
        ),
      ],
    );
  }
}
