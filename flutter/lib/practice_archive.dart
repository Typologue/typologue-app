part of 'main.dart';

class _PracticeArchive {
  _PracticeArchive(this.language, {this.expanded = false});

  final String language;
  final entries = <Json>[];
  bool expanded;
  bool loaded = false;
  bool loading = false;
  bool failed = false;
  String? nextCursor;
}

extension _PracticeArchiveScreens on _TypologueState {
  void invalidatePracticeArchive({bool keepExpanded = false}) {
    final previous = practiceArchive;
    practiceArchive =
        keepExpanded &&
            previous != null &&
            previous.language == preferences.target
        ? _PracticeArchive(preferences.target, expanded: previous.expanded)
        : null;
  }

  Future<void> refreshExpandedArchive() async {
    final archive = practiceArchive;
    if (archive != null &&
        archive.expanded &&
        !archive.loaded &&
        !archive.failed) {
      await loadPracticeArchive(archive);
    }
  }

  Future<void> loadPracticeArchive(
    _PracticeArchive archive, {
    bool more = false,
  }) async {
    bool current() =>
        mounted &&
        identical(practiceArchive, archive) &&
        archive.language == preferences.target;
    final cursor = more ? archive.nextCursor : null;
    if (!current() ||
        library?['canReviewArchivedPractice'] != true ||
        archive.loading ||
        (more && cursor == null))
      return;
    changeReview(() {
      archive.loading = true;
      archive.failed = false;
    });
    try {
      final data = object(
        await engine.call('listPracticeSessions', {
          'language': archive.language,
          'current': false,
          'limit': 20,
          'cursor': ?cursor,
        }),
      );
      if (!current()) return;
      final entries = objects(data['sessions']);
      final next = data['nextCursor'] as String?;
      changeReview(() {
        if (!more) archive.entries.clear();
        archive.entries.addAll(entries);
        archive.loaded = true;
        archive.nextCursor = next;
      });
    } catch (failure) {
      debugPrint(failure.toString());
      if (current()) changeReview(() => archive.failed = true);
    } finally {
      if (current()) changeReview(() => archive.loading = false);
    }
  }

  void togglePracticeArchive() {
    final current = practiceArchive;
    final archive = current != null && current.language == preferences.target
        ? current
        : _PracticeArchive(preferences.target);
    changeReview(() {
      practiceArchive = archive;
      archive.expanded = !archive.expanded;
      if (!archive.expanded) archiveOpening = null;
    });
    unawaited(refreshExpandedArchive());
  }

  String archiveStatus(Json entry) => t(
    entry['status'] == 'completed'
        ? 'draft.complete'
        : 'history.archive.unfinished',
  );

  String archiveMetadata(Json entry) {
    final timestamp = entry['archivedAt'];
    final range = entry['range'];
    return [
      if (timestamp is int && timestamp >= 0 && timestamp <= 8640000000000000)
        '${DateTime.fromMillisecondsSinceEpoch(timestamp, isUtc: true).toIso8601String().split('.').first.replaceFirst('T', ' ')} UTC',
      t('history.archive.revision', {'revision': entry['revision']}),
      if (range is Map)
        portionRangeLabel(range['start'] as int, range['end'] as int),
    ].join(' \u00b7 ');
  }

  String archiveTitle(Json entry) {
    if (entry['title'] case final String name when name.isNotEmpty) return name;
    final sources = [
      ...objects(library?['lessons'] ?? const []),
      ...objects(library?['works'] ?? const []),
    ];
    final item = sources
        .where(
          (source) =>
              source['id'] == entry['articleId'] &&
              source['revision'] == entry['revision'],
        )
        .firstOrNull;
    return item?['title'] as String? ?? t('history.archive.unavailable');
  }

  Future<void> openArchivedPractice(
    _PracticeArchive archive,
    Json entry,
  ) async {
    final id = entry['id'] as String;
    if (archiveOpening?.id == id) return;
    final openedWithKeyboard = keyboardFocus;
    final returnScroll = scrollOffset;
    final request = (id: id, ticket: Object());
    bool current() =>
        mounted &&
        identical(archiveOpening?.ticket, request.ticket) &&
        identical(practiceArchive, archive) &&
        archive.expanded &&
        archive.language == preferences.target &&
        page == 'practice' &&
        selection == null &&
        personalEntry == null &&
        mistakeDrill == null;
    final track = tracks
        .where(
          (row) =>
              row['target'] == archive.language &&
              row['reference'] == reference,
        )
        .firstOrNull;
    changeReview(() {
      archiveOpening = request;
      error = '';
    });
    try {
      final data = object(
        await engine.call('resumePractice', {
          'sessionId': id,
          if (track != null) 'trackId': track['id'],
        }),
      );
      if (!current()) return;
      final session = object(data['session']);
      if (session['id'] != id ||
          session['current'] != false ||
          data['checkpoint']?['sessionId'] != id ||
          data['planId'] != entry['planId']) {
        throw StateError('Unavailable archived practice session');
      }
      final address = object(session['selection']);
      libraryScroll = returnScroll;
      changeReview(() {
        clearStudy();
        origin = 'practice';
        selection = address;
        archivedPractice = {...entry, ...session};
        loadPracticeStudy(data);
        if (preferences.enabled('summary') && library?['canAnalyze'] == true) {
          overviewResult = {'state': 'pending', 'summary': null};
        }
      });
      restoreScroll(0, openedWithKeyboard ? reviewBackFocus : null);
      if (overviewResult != null)
        unawaited(refreshOverview(address, activeReferences));
    } catch (failure) {
      if (current()) report(failure, 'history.archive.unavailable');
    } finally {
      if (mounted && identical(archiveOpening?.ticket, request.ticket)) {
        final restoreFocus = openedWithKeyboard && current();
        changeReview(() {
          archiveOpening = null;
          if (restoreFocus) archiveFocusId = id;
        });
        if (restoreFocus) archiveRowFocus.requestFocus();
      }
    }
  }

  Widget archiveRow(_PracticeArchive archive, Json entry) {
    final name = archiveTitle(entry);
    final details = [
      archiveMetadata(entry),
      archiveStatus(entry),
    ].join(' \u00b7 ');
    final VoidCallback? open = archiveOpening?.id == entry['id']
        ? null
        : () => openArchivedPractice(archive, entry);
    return ListTile(
      title: Text(name),
      subtitle: Text(details),
      trailing: MergeSemantics(
        child: Semantics(
          hint: details,
          child: action(
            t('review.open'),
            open,
            focusNode: archiveFocusId == entry['id'] ? archiveRowFocus : null,
            semanticsLabel: t('history.archive.action', {'title': name}),
          ),
        ),
      ),
    );
  }

  Widget earlierPractice() {
    if (library?['canReviewArchivedPractice'] != true)
      return const SizedBox.shrink();
    final current = practiceArchive;
    final archive = current?.language == preferences.target ? current : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(child: title(t('history.archive.title'), size: 16)),
            action(
              t(
                archive?.expanded == true
                    ? 'history.archive.hide'
                    : 'history.archive.show',
              ),
              togglePracticeArchive,
            ),
          ],
        ),
        if (archive != null && archive.expanded) ...[
          const SizedBox(height: 10),
          if (archive.entries.isNotEmpty)
            card(
              Column(
                children: [
                  for (final (index, entry) in archive.entries.indexed) ...[
                    if (index != 0) Divider(color: edge),
                    archiveRow(archive, entry),
                  ],
                ],
              ),
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
            ),
          if (archive.loading)
            label(t('draft.loading'))
          else if (archive.failed) ...[
            label(t('history.archive.failed')),
            action(
              t('draft.reload'),
              () => loadPracticeArchive(archive, more: archive.loaded),
            ),
          ] else if (archive.nextCursor != null)
            action(
              t('history.archive.load_more'),
              () => loadPracticeArchive(archive, more: true),
            )
          else if (archive.loaded && archive.entries.isEmpty)
            label(t('history.archive.empty')),
        ],
        const SizedBox(height: 20),
      ],
    );
  }
}
