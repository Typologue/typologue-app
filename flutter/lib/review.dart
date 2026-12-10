part of 'main.dart';

enum ReviewTab { article, word, grammar }

enum ReviewFilter { all, unfamiliar, mistyped }

const _classificationAxes = [
  'partOfSpeech',
  'entity',
  'lexical',
  'publisherGrade',
];
const _publisherGrades = ['beginner', 'intermediate', 'advanced', 'ungraded'];
const _reviewContentWidth = 1240.0;

typedef ReviewAnchor = ({int sentence, int start, int end});
typedef ReviewSourceOrigin = (String, ReviewAnchor, int?);
typedef _ReviewResults = ({Widget controls, Widget? list, Widget? source});

class ReviewWord {
  ReviewWord(this.id, this.sense, this.occurrences, this.unfamiliar);

  factory ReviewWord.fromJson(Json json) =>
      ReviewWord(json['id'] as String, object(json['sense']), [
        for (final pair in json['occurrences'] as List)
          (
            sentence: pair[0] as int,
            start: pair[1] as int,
            end: (pair[1] as int) + 1,
          ),
      ], json['unfamiliar'] == true);

  final String id;
  final Json sense;
  final List<ReviewAnchor> occurrences;
  bool unfamiliar;
}

class ReviewState {
  bool portion = false;
  double? portionCompletionScroll;
  ReviewTab tab = ReviewTab.article;
  final tabScroll = <ReviewTab, ({double offset, bool pinned})>{};
  final headingKey = GlobalKey();
  ReviewFilter filter = ReviewFilter.all;
  final classifications = <String, String>{};
  final wordLevels = <String, String>{};
  final grammarLevels = <String, String>{};
  String? wordId;
  List<ReviewWord>? words;
  bool wordsFailed = false;
  int? sentenceFilter;
  ({int sentence, int point})? grammarPosition;
  ReviewAnchor? occurrence;
  List<Json>? occurrenceContext;
  Object? occurrenceContextRequest;
  ReviewWord? detail;
  Json? favorite;
  ({ReviewWord word, LexicalRelationSeed seed, Json data})? detailRelations;
  int? detailRelationOpener;
  bool savingFavorite = false;
  bool saving = false;
  double detailScroll = 0;
  ({String word, bool row})? detailOpener;
  double occurrenceScroll = 0;
  int occurrenceViewportWidth = 0;
  double overviewScroll = 0;
  ReviewSourceOrigin? occurrenceOrigin;
  bool occurrenceOpenedWithKeyboard = false;
  bool returnToSourceOverview = false;
  Object? nextLessonRequest;
  _NextLessonOverview? nextLesson;
  final anchorKey = GlobalKey();

  bool get overlaysStudy => occurrence != null || detail != null;
}

class _NextLessonOverview {
  _NextLessonOverview(this.selection, this.preview, this.returnScroll);

  final Json selection;
  final Json preview;
  final double returnScroll;
  Json? result;
  int request = 0;
  bool starting = false;

  String? get summaryText =>
      ((result?['summary'] ?? preview['lesson']['summary'])?['text'])
          as String?;
}

extension _ReviewScreens on _TypologueState {
  double get scrollOffset => scroll.hasClients ? scroll.offset : 0;

  List<Json> get resumablePortions =>
      objects(library?['resumablePortions'] ?? const []);

  Json? resumablePortionFor(Json work) => resumablePortions
      .where(
        (entry) =>
            entry['workId'] == work['id'] &&
            entry['revision'] == work['revision'],
      )
      .firstOrNull;

  Future<void> openSavedPortion(
    Json entry,
    Json work, {
    double? returnScroll,
  }) async {
    final support = tracks.where((track) => track['target'] == work['target']);
    final transport =
        support.where((track) => track['reference'] == reference).firstOrNull ??
        support.firstOrNull;
    if (transport == null) return;
    libraryScroll = returnScroll ?? scrollOffset;
    final saved = entry['checkpoint'];
    final openedWithKeyboard = keyboardFocus;
    final address = {
      'trackId': transport['id'],
      'lessonId': entry['lessonId'],
      'revision': entry['revision'],
    };
    changeReview(() {
      clearStudy();
      origin = 'practice';
      activeWork = (
        address: {
          'trackId': transport['id'],
          'workId': work['id'],
          'revision': work['revision'],
        },
        chapter: entry['chapter'] as String?,
        characters: entry['characters'] as int,
      );
      reviewState.portion = saved == null;
    });
    await openSelection(
      address,
      articleId: entry['workId'] as String,
      sessionId: saved?['sessionId'] as String?,
    );
    if (mounted &&
        identical(selection, address) &&
        reviewState.portion &&
        complete) {
      restoreScroll(0, openedWithKeyboard ? reviewBackFocus : null);
    }
  }

  String? completionDate(Object? lessonId, Object? revision) {
    final dates = objects(library?['completionDates'] ?? const []);
    for (final date in dates) {
      if (date['lessonId'] == lessonId && date['revision'] == revision) {
        return date['day'] as String;
      }
    }
    return null;
  }

  Widget recentPractice() {
    final days = objects(library?['recentPractice'] ?? const [])
        .where((day) => day['language'] == preferences.target)
        .toList();
    if (days.isEmpty) return const SizedBox.shrink();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(t('history.title'), size: 16),
        const SizedBox(height: 10),
        card(
          Column(
            children: [
              for (final (index, day) in days.indexed) ...[
                if (index > 0) const Divider(),
                ListTile(
                  title: Text(day['day'] as String),
                  subtitle: Text(
                    [
                      t('history.practiced', {'count': day['passages'] as int}),
                      t('history.completed', {
                        'count': day['completed'] as int,
                      }),
                    ].join(' · '),
                  ),
                ),
              ],
            ],
          ),
        ),
        const SizedBox(height: 20),
      ],
    );
  }

  Widget savedPortionRow(Json entry, Json work) {
    final range = object(entry['range']);
    final start = range['start'] as int;
    final end = range['end'] as int;
    final count = end - start;
    final rangeLabel = portionRangeLabel(start, end);
    final saved = entry['checkpoint'];
    final caption = [
      if (entry['chapter'] case final String chapter when saved != null)
        chapter,
      rangeLabel,
      if (saved != null && count > 1)
        t('draft.sentence_counter', {
          'current': (saved['sentence'] as int) + 1,
          'total': count,
        })
      else if (completionDate(entry['lessonId'], entry['revision'])
          case final String date when saved == null)
        date,
      if (work['historical'] == true)
        t('import.article.earlier_revision', {
          'revision': work['revision'] as int,
        }),
    ].join(' \u00b7 ');
    final titleText = work['title'] as String;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 9),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [title(titleText, size: 17), label(caption)],
            ),
          ),
          const SizedBox(width: 8),
          action(
            t(saved == null ? 'review.open' : 'practice.continue_practice'),
            () => openSavedPortion(entry, work),
            primary: saved != null,
            focusNode:
                saved == null &&
                    libraryReviewFocusId ==
                        (
                          lessonId: entry['lessonId'],
                          revision: entry['revision'],
                          portion: true,
                        )
                ? libraryReviewRowFocus
                : null,
            semanticsLabel: t(
              saved == null ? 'portion.review_range' : 'portion.resume_range',
              {'title': titleText, 'range': rangeLabel},
            ),
          ),
        ],
      ),
    );
  }

  Widget completedPortionList(List<Json> works) {
    final rows = <Widget>[];
    for (final item in objects(library!['completedPortions'] ?? const [])) {
      final work = works
          .where(
            (entry) =>
                entry['id'] == item['workId'] &&
                entry['revision'] == item['revision'],
          )
          .firstOrNull;
      if (work == null) continue;
      if (rows.isNotEmpty) rows.add(Divider(color: edge));
      rows.add(savedPortionRow(item, work));
    }
    if (rows.isEmpty) return const SizedBox.shrink();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(t('review.completed_portions'), size: 16),
        const SizedBox(height: 10),
        card(
          Column(children: rows),
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
        ),
        const SizedBox(height: 20),
      ],
    );
  }

  void restoreScroll([double offset = 0, FocusNode? focus]) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && scroll.hasClients) {
        scroll.jumpTo(offset.clamp(0.0, scroll.position.maxScrollExtent));
        if (focus?.context?.mounted == true) focus!.requestFocus();
      }
    });
  }

  Future<void> reviewLibrary({LibraryArticleSource? source}) async {
    final destination = origin;
    final offset = libraryScroll;
    final keyboard = keyboardFocus;
    final archiveId = keyboard ? (archivedPractice?['id'] as String?) : null;
    final reviewRow =
        keyboard &&
            archivedPractice == null &&
            destination == 'practice' &&
            complete &&
            !overview &&
            (activeWork == null ||
                reviewState.portion &&
                    reviewState.portionCompletionScroll == null)
        ? (
            lessonId: selection?['lessonId'],
            revision: selection?['revision'],
            portion: reviewState.portion,
          )
        : null;
    changeReview(() {
      clearStudy();
      page = destination;
      archiveFocusId = archiveId;
      libraryReviewFocusId = reviewRow;
      libraryArticleCaller = source;
    });
    await load();
    if (mounted && page == 'practice' && selection == null) {
      await refreshExpandedArchive();
    } else if (mounted && page == 'discover' && selection == null) {
      await loadDiscovery();
    }
    if (mounted && page == destination && selection == null) {
      restoreScroll(
        offset,
        archiveId != null
            ? archiveRowFocus
            : reviewRow != null
            ? libraryReviewRowFocus
            : keyboard && source != null
            ? libraryArticleCallerFocus
            : null,
      );
    }
  }

  Json? reviewSelection() {
    final selected = selection;
    final target = lesson?['target'];
    final transport = tracks
        .where(
          (entry) =>
              entry['target'] == target && entry['reference'] == reference,
        )
        .firstOrNull;
    return selected != null && transport != null
        ? {...selected, 'trackId': transport['id']}
        : null;
  }

  Future<void> loadReviewWords() async {
    final transport = reviewSelection();
    if (transport == null) return;
    final identity = selection;
    final state = reviewState;
    changeReview(() => state.wordsFailed = false);
    try {
      final rows = objects(await engine.call('reviewVocabulary', transport));
      if (!mounted ||
          !identical(selection, identity) ||
          reviewSelection()?['trackId'] != transport['trackId']) {
        return;
      }
      changeReview(() => state.words = rows.map(ReviewWord.fromJson).toList());
    } catch (failure) {
      if (mounted && identical(selection, identity)) {
        debugPrint(failure.toString());
        changeReview(() => state.wordsFailed = true);
      }
    }
  }

  void showStudyWordDetail() {
    final requested = address(word: true);
    final unitIndex = requested?['unit'] as int?;
    if (requested == null || unitIndex == null) return;
    final item = objects(sentence['units'])[unitIndex];
    final suggested = contextualWord(lineIndex, unitIndex);
    final sense =
        suggested?.sense ?? senses.firstOrNull ??
        {
          'headword': item['text'],
          'reading': item['reading'] ?? '',
          'gloss': '',
          'source': '',
        };
    showWordDetail(
      ReviewWord('', sense, [
        (sentence: lineIndex, start: unitIndex, end: unitIndex + 1),
      ], false),
    );
  }

  void showWordDetail(ReviewWord word, {bool viaRow = false}) {
    final keyboard = keyboardFocus;
    inputFocus.unfocus();
    changeReview(() {
      reviewState.detailScroll = scrollOffset;
      reviewState.detail = word;
      reviewState.detailOpener = (word: word.id, row: viaRow);
      reviewState.occurrenceOrigin = null;
      if (word.id.isNotEmpty) reviewState.wordId = word.id;
      reviewState.favorite = null;
      reviewState.detailRelations = null;
      reviewState.detailRelationOpener = null;
    });
    restoreScroll(0, keyboard ? wordDetailBackFocus : null);
    unawaited(refreshPersonalFavorite());
  }

  Json? personalWordTarget() {
    final word = reviewState.detail;
    final selected = reviewSelection() ?? selection;
    if (word == null || selected == null) return null;
    final anchor = reviewWordAnchor(word);
    final source = word.sense['source'] as String;
    return {
      'kind': 'word',
      'selection': selected,
      'sentence': anchor.sentence,
      'unit': anchor.start,
      if (checkpoint?['sessionId'] case final String sessionId)
        'sessionId': sessionId,
      if (source.isNotEmpty)
        'sense': {'source': source, 'entry': word.sense['entry'] ?? ''},
    };
  }

  Future<void> refreshPersonalFavorite() async {
    final original = reviewState.detail;
    final target = personalWordTarget();
    if (target == null) return;
    try {
      final result = object(await engine.call('getPersonalItem', target));
      if (mounted && identical(original, reviewState.detail)) {
        changeReview(() => reviewState.favorite = result);
      }
    } catch (failure) {
      if (mounted && identical(original, reviewState.detail)) report(failure);
    }
  }

  Future<void> flipPersonalFavorite() async {
    final original = reviewState.detail;
    final saved = reviewState.favorite;
    final target = personalWordTarget();
    if (saved == null || target == null || reviewState.savingFavorite) return;
    changeReview(() => reviewState.savingFavorite = true);
    try {
      await engine.call('editPersonalItem', {
        'target': target,
        'expectedVersion': saved['version'],
        'mutationId': newMutationId(),
        'action': 'setFavorite',
        'favorite': saved['favorite'] != true,
      });
    } catch (failure) {
      if (mounted && identical(original, reviewState.detail)) report(failure);
    } finally {
      if (mounted && identical(original, reviewState.detail)) {
        changeReview(() => reviewState.savingFavorite = false);
        await refreshPersonalFavorite();
      }
    }
  }

  void openPersonal(PersonalEntry entry, {FocusNode? returnFocus}) {
    inputFocus.unfocus();
    final previous = scrollOffset;
    changeReview(() {
      personalEntry = entry;
      personalReturnScroll = previous;
      personalReturnFocus = returnFocus;
    });
    restoreScroll();
  }

  void showPersonalElements() {
    final selected = reviewSelection() ?? selection;
    if (selected == null || lesson == null) return;
    openPersonal(
      (
        kind: 'elements',
        target: null,
        selection: selected,
        title: lesson!['title'] as String,
        incomingRelation: null,
      ),
      returnFocus: keyboardFocus && reviewElementsFocus.hasFocus
          ? reviewElementsFocus
          : null,
    );
  }

  void showPersonalGrammar(int sentence, int point) {
    final selected = reviewSelection() ?? selection;
    if (selected == null) return;
    final target = {
      'kind': 'grammar',
      'selection': selected,
      'sentence': sentence,
      'point': point,
    };
    openPersonal((
      kind: 'item',
      target: target,
      selection: null,
      title: null,
      incomingRelation: null,
    ));
  }

  void showPersonalNote(Json target) {
    openPersonal(
      (
        kind: 'note',
        target: target,
        selection: null,
        title: null,
        incomingRelation: null,
      ),
      returnFocus: keyboardFocus && reviewNoteFocus.hasFocus
          ? reviewNoteFocus
          : null,
    );
  }

  Widget personalView(bool compact) => PersonalScreen(
    key: ValueKey(personalEntry),
    engine: engine,
    entry: personalEntry!,
    focusBackOnEntry: personalReturnFocus != null,
    t: t,
    locale: locale,
    compact: compact,
    crossArticleReview: library?['canReviewAcrossArticles'] != false,
    originSessionId: personalEntry?.kind == 'elements'
        ? (checkpoint?['sessionId'] as String?)
        : null,
    scroll: scroll,
    accent: accent,
    edge: edge,
    tint: tint,
    onBack: () {
      final focus = personalReturnFocus;
      changeReview(() {
        personalEntry = null;
        personalReturnFocus = null;
      });
      restoreScroll(personalReturnScroll, focus);
    },
    onChanged: () => unawaited(refreshPersonalFavorite()),
    sourceAttribution: (credit) => source(
      credit['source'] as String,
      caption: credit['name'] as String?,
      external: credit['url'] as String?,
      useRegistry: false,
    ),
    buildOverview: buildLinkedOverview,
    overviewReferences: articleReferences,
    canAnalyzeOverview:
        preferences.enabled('summary') && library?['canAnalyze'] == true,
    speakOverview: playPersonalOverviewSpeech,
    stopOverviewSpeech: stopSpeech,
  );

  Widget buildLinkedOverview({
    required bool compact,
    required Json preview,
    required Json? result,
    required List<String> references,
    required FocusNode backFocus,
    required VoidCallback back,
    required void Function(String part) speak,
    required VoidCallback retry,
    required void Function(String reference, String digest) retryTranslation,
    VoidCallback? start,
  }) {
    final article = object(preview['lesson']);
    final speech = overviewSpeechFor(preview);
    final hasAudio = preview['hasAudio'] == true;
    final hasLocalVoice = localSpeech.available(article['target'] as String);
    final hasPassage =
        (speech?['passageClip'] as bool? ?? hasAudio) ||
        (speech?['sentenceClips'] as List?)?.isNotEmpty == true;
    final generated = result?['summary'];
    final hasSummary = generated is Map
        ? generated['speechDigest'] is String
        : speech?['summary'] as bool? ?? hasAudio;
    return overviewLayout(
      compact,
      article,
      back: back,
      backFocus: backFocus,
      start: start,
      speak: hasPassage || hasLocalVoice ? () => speak('passage') : null,
      summary: preferences.enabled('summary')
          ? articleSummary(
              article,
              result,
              references,
              speak: hasSummary || hasLocalVoice
                  ? () => speak('summary')
                  : null,
              retry: retry,
              retryTranslation: retryTranslation,
            )
          : null,
    );
  }

  Json? overviewSpeechFor(Json preview) {
    final speech = preview['overviewSpeech'];
    return speech is Map ? object(speech) : null;
  }

  Future<void> playPersonalOverviewSpeech(
    Json selection,
    Json preview,
    String part,
    Json? result,
    bool Function() isCurrent,
  ) => playOverviewSpeech(
    selection,
    object(preview['lesson']),
    overviewSpeechFor(preview),
    preview['hasAudio'] == true,
    part,
    result,
    isCurrent,
  );

  Json? get nextCourseLesson {
    final current = lesson;
    if (current == null ||
        !complete ||
        activeWork != null ||
        archivedPractice != null ||
        library?['canPreviewArticleOverview'] != true) {
      return null;
    }
    final lessons = objects(library?['lessons'] ?? const []);
    final summary = lessons
        .where(
          (item) =>
              item['id'] == current['id'] &&
              item['revision'] == current['revision'],
        )
        .firstOrNull;
    final id = summary?['nextLessonId'];
    if (id is! String) return null;
    return lessons
        .where(
          (item) =>
              item['id'] == id &&
              item['target'] == current['target'] &&
              item['historical'] != true,
        )
        .firstOrNull;
  }

  Future<void> openNextCourseLesson(Json next) async {
    final caller = selection;
    final state = reviewState;
    if (caller == null ||
        state.nextLesson != null ||
        state.nextLessonRequest != null)
      return;
    final request = state.nextLessonRequest = Object();
    final transport = tracks
        .where(
          (track) =>
              track['target'] == next['target'] &&
              track['reference'] == reference,
        )
        .firstOrNull;
    final address = {
      'trackId': transport?['id'] ?? caller['trackId'],
      'lessonId': next['id'],
      'revision': next['revision'],
    };
    bool current() =>
        mounted &&
        page == 'practice' &&
        identical(selection, caller) &&
        identical(reviewState, state) &&
        identical(state.nextLessonRequest, request) &&
        !overview &&
        state.nextLesson == null &&
        personalEntry == null &&
        mistakeDrill == null &&
        !reviewState.overlaysStudy;
    try {
      final preview = object(
        await engine.call('previewArticleOverview', address),
      );
      if (!current()) return;
      final nextOverview = _NextLessonOverview(address, preview, scrollOffset);
      changeReview(() => state.nextLesson = nextOverview);
      restoreScroll(0, overviewBackFocus);
      if (preferences.enabled('summary') && library?['canAnalyze'] == true) {
        unawaited(refreshNextCourseOverview(nextOverview));
      }
    } catch (failure) {
      if (current()) report(failure);
    } finally {
      if (identical(state.nextLessonRequest, request))
        state.nextLessonRequest = null;
    }
  }

  List<String> nextCourseReferences(_NextLessonOverview next) {
    final target = next.preview['lesson']['target'] as String;
    return preferences.references(target, supported(target));
  }

  Future<void> refreshNextCourseOverview(
    _NextLessonOverview next, {
    bool retry = false,
    SummaryTranslationRetry? retryTranslation,
  }) {
    final request = ++next.request;
    return observeArticleOverview(
      engine,
      next.selection,
      nextCourseReferences(next),
      isCurrent: () =>
          mounted &&
          identical(reviewState.nextLesson, next) &&
          next.request == request,
      currentResult: () => next.result,
      onResult: (result) {
        final before = next.summaryText;
        changeReview(() => next.result = result);
        if (speakingSummary && before != next.summaryText) stopSpeech();
      },
      retry: retry,
      retryTranslation: retryTranslation,
    );
  }

  Future<void> startNextCourseLesson(_NextLessonOverview next) async {
    if (next.starting) return;
    next.starting = true;
    bool current() => mounted && identical(reviewState.nextLesson, next);
    try {
      final loaded = await engine.openPracticeSelection(
        next.selection,
        preferences.inputProfile(next.preview['lesson']['target'] as String),
        managed: library?['canManagePracticeSessions'] == true,
        current: current,
        sessionId: next.preview['checkpoint']['sessionId'] as String?,
      );
      if (!current() || loaded == null) return;
      changeReview(clearStudy);
      await openSelection(next.selection, prepared: loaded);
    } catch (failure) {
      if (current()) report(failure);
    } finally {
      next.starting = false;
    }
  }

  Widget nextCourseOverview(
    _NextLessonOverview next,
    bool compact,
    VoidCallback? start,
  ) => buildLinkedOverview(
    compact: compact,
    preview: next.preview,
    result: next.result,
    references: nextCourseReferences(next),
    backFocus: overviewBackFocus,
    back: () {
      final keyboard = keyboardFocus;
      changeReview(() => reviewState.nextLesson = null);
      restoreScroll(next.returnScroll, keyboard ? reviewNextLessonFocus : null);
    },
    start: start,
    speak: (part) {
      final text = next.summaryText;
      unawaited(
        playPersonalOverviewSpeech(
          next.selection,
          next.preview,
          part,
          next.result,
          () =>
              mounted &&
              identical(reviewState.nextLesson, next) &&
              (part != 'summary' || next.summaryText == text),
        ),
      );
    },
    retry: () => unawaited(refreshNextCourseOverview(next, retry: true)),
    retryTranslation: (reference, digest) => unawaited(
      refreshNextCourseOverview(
        next,
        retry: true,
        retryTranslation: (reference: reference, digest: digest),
      ),
    ),
  );

  FocusNode? focusForSourceOpener(ReviewSourceOrigin origin) =>
      reviewState.occurrenceOrigin == origin ? sourceReturnFocus : null;

  void showOccurrence(ReviewSourceOrigin origin) {
    final anchor = origin.$2;
    final keyboard = keyboardFocus;
    inputFocus.unfocus();
    changeReview(() {
      reviewState.occurrenceScroll = scrollOffset;
      reviewState.occurrenceViewportWidth = web.window.innerWidth;
      reviewState.occurrence = anchor;
      reviewState.occurrenceContext = null;
      reviewState.occurrenceContextRequest = null;
      reviewState.occurrenceOrigin = origin;
      reviewState.occurrenceOpenedWithKeyboard = keyboard;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !scroll.hasClients || reviewState.occurrence != anchor) {
        return;
      }
      scroll.jumpTo(0);
      final target = reviewState.anchorKey.currentContext;
      if (target != null) {
        Scrollable.ensureVisible(
          target,
          alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
        );
      }
      if (keyboard) sourceSentenceFocus.requestFocus();
    });
    final selected = selection;
    if (selected != null && lesson?['workId'] is String) {
      unawaited(loadOccurrenceContext(reviewState, selected, anchor));
    }
  }

  Future<void> loadOccurrenceContext(
    ReviewState state,
    Json selected,
    ReviewAnchor anchor,
  ) async {
    final request = Object();
    state.occurrenceContextRequest = request;
    bool current() =>
        mounted &&
        identical(reviewState, state) &&
        identical(selection, selected) &&
        identical(state.occurrenceContextRequest, request);
    double? highlightedTop() {
      final render = state.anchorKey.currentContext?.findRenderObject();
      return render is RenderBox && render.attached
          ? render.localToGlobal(Offset.zero).dy
          : null;
    }

    try {
      final lines = objects(
        await engine.call('getPassageContext', {
          'selection': selected,
          'sentence': anchor.sentence,
          'units': [anchor.start, anchor.end],
        }),
      );
      if (!current()) return;
      final previous = highlightedTop();
      changeReview(() => state.occurrenceContext = lines);
      if (previous != null) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!current() || !scroll.hasClients) return;
          final top = highlightedTop();
          if (top != null) {
            scroll.jumpTo(
              (scroll.offset + top - previous).clamp(
                0.0,
                scroll.position.maxScrollExtent,
              ),
            );
          }
        });
      }
    } catch (failure) {
      debugPrint('Could not load original passage context: $failure');
    }
  }

  void closeOccurrence({required bool compact}) {
    final keyboard = keyboardFocus || reviewState.occurrenceOpenedWithKeyboard;
    final revealRow =
        reviewState.occurrenceViewportWidth != web.window.innerWidth ||
        (compact && reviewState.occurrenceOrigin?.$1 == 'review-pane');
    changeReview(() {
      reviewState.occurrence = null;
      reviewState.occurrenceContext = null;
      reviewState.occurrenceContextRequest = null;
    });
    restoreScroll(reviewState.occurrenceScroll);
    if (keyboard) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final opener = sourceReturnFocus.context;
        if (mounted && opener?.mounted == true) {
          if (revealRow)
            unawaited(Scrollable.ensureVisible(opener!, alignment: .5));
          sourceReturnFocus.requestFocus();
        }
      });
    }
  }

  Future<void> setUnfamiliar(ReviewWord word) async {
    final transport = reviewSelection();
    if (transport == null || reviewState.saving) return;
    final state = reviewState;
    changeReview(() => state.saving = true);
    try {
      final next = !word.unfamiliar;
      await engine.call('setReviewUnfamiliar', {
        'selection': transport,
        'id': word.id,
        'unfamiliar': next,
      });
      if (mounted && identical(reviewState, state)) {
        changeReview(() => word.unfamiliar = next);
      }
    } catch (failure) {
      if (mounted && identical(reviewState, state)) report(failure);
    } finally {
      if (mounted && identical(reviewState, state)) {
        changeReview(() => state.saving = false);
      }
    }
  }

  Future<void> playReviewAudio(ReviewAnchor anchor, {bool word = false}) async {
    final selected = selection;
    if (selected == null) return;
    final scope = speechScope;
    await playSourceSpeech({
      'selection': selected,
      'sentence': anchor.sentence,
      if (word) 'unit': anchor.start,
    }, () => speechScope == scope);
  }

  Widget reviewSpeaker(String label, VoidCallback played) =>
      SpeakerButton(label: label, color: accent, onPressed: played);

  Widget reviewHeader(
    String heading,
    VoidCallback back, {
    String backLabel = 'common.back',
    FocusNode? backFocus,
  }) => Padding(
    padding: const EdgeInsets.only(bottom: 16),
    child: Row(
      children: [
        backButton(back, key: backLabel, focusNode: backFocus),
        Expanded(child: title(t(heading))),
      ],
    ),
  );

  TextStyle get skippedUnitStyle => TextStyle(
    color: ink,
    backgroundColor: tint,
    decoration: TextDecoration.underline,
    decorationColor: accent,
    decorationStyle: TextDecorationStyle.dashed,
  );

  Iterable<Widget> reviewPassageSentences(double fontSize) sync* {
    final skippedBySentence = <int, Set<int>>{};
    for (final (sentence, unit) in skippedUnits) {
      (skippedBySentence[sentence] ??= {}).add(unit);
    }
    final language = lesson!['target'] as String;
    final style = TextStyle(fontSize: fontSize, height: 1.8);
    for (final (index, line) in sentences.indexed) {
      final name = dialogueSpeaker(
        line['speaker'],
        index == 0 ? null : sentences[index - 1]['speaker'],
      );
      if (name != null) yield name;
      final skipped = skippedBySentence[index] ?? const <int>{};
      final annotated = annotatedSentence(
        line,
        language,
        fontSize,
        skipped: skipped,
      );
      if (annotated != null) {
        yield Padding(
          padding: const EdgeInsets.only(bottom: 8),
          child: annotated,
        );
      } else if (skipped.isEmpty) {
        yield Text(line['text'] as String, style: style);
      } else {
        yield Text.rich(
          TextSpan(
            children: [
              for (final (position, unit) in objects(line['units']).indexed)
                TextSpan(
                  text: unit['text'] as String,
                  style: skipped.contains(position) ? skippedUnitStyle : null,
                ),
            ],
          ),
          style: style,
        );
      }
      if (skipped.isNotEmpty) {
        yield label(t('review.sentence_skipped'), size: 13, color: ink);
      }
    }
  }

  Widget readReviewPassage(bool compact) => card(
    Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (hasPassageAudio)
          Align(
            alignment: Alignment.centerRight,
            child: speaker(part: 'passage'),
          ),
        ...reviewPassageSentences(compact ? 17 : 22),
      ],
    ),
    color: paper,
  );

  Widget portionCompletePage(bool compact) {
    final work = activeWork!;
    final amount = t('portion.character_count', {'count': work.characters});
    return reviewSheet([
      reviewHeader(
        'review.portion_complete',
        reviewLibrary,
        backLabel: 'draft.back_to_library',
      ),
      card(
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            title(lesson!['title'] as String, size: 22),
            label(
              work.chapter == null
                  ? amount
                  : t('review.portion_chapter_amount', {
                      'chapter': work.chapter!,
                      'amount': amount,
                    }),
            ),
            const SizedBox(height: 12),
            ...reviewPassageSentences(compact ? 17 : 21),
            if (hasPassageAudio)
              Align(
                alignment: Alignment.centerRight,
                child: speaker(part: 'passage'),
              ),
          ],
        ),
        color: paper,
      ),
      const SizedBox(height: 12),
      Row(
        children: [
          Expanded(
            child: action(t('review.open'), () {
              final offset = scrollOffset;
              final keyboard = keyboardFocus;
              changeReview(() {
                reviewState.portion = true;
                reviewState.portionCompletionScroll = offset;
                reviewState.tab = ReviewTab.article;
                reviewState.tabScroll.clear();
              });
              restoreScroll(0, keyboard ? reviewBackFocus : null);
            }, focusNode: portionReviewFocus),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: action(
              t('review.choose_next_portion'),
              nextPortion,
              primary: true,
              focusNode: portionNextFocus,
            ),
          ),
        ],
      ),
      const SizedBox(height: 10),
      action(
        t('review.language_elements'),
        showPersonalElements,
        focusNode: reviewElementsFocus,
      ),
      const SizedBox(height: 8),
      action(
        t('mistakes.title'),
        () => openMistakes(portionMistakesFocus, current: true),
        focusNode: portionMistakesFocus,
      ),
      const SizedBox(height: 8),
      action(t('draft.restart'), () => mutate()),
    ]);
  }

  Widget reviewMetrics(bool compact) {
    final savedElapsed = checkpoint?['elapsedMs'] as int? ?? 0;
    final rate = pace(savedElapsed);
    final score = accuracy;
    final unavailable = t('practice.metrics.unavailable');
    final characters = practiceMetric('characters');
    final words = practiceMetric('words');
    String countLabel(String key) => archivedPractice != null && !complete
        ? '${t('review.article_tab')} \u00b7 ${t(key)}'
        : t(key);
    final metrics = [
      (duration(savedElapsed), t('review.metric.study_time'), '', null),
      (
        rate == null
            ? unavailable
            : t('practice.metrics.pace', {'value': rate, 'unit': paceUnit}),
        t('review.metric.pace'),
        '',
        rate == null
            ? t('practice.metrics.pace_unavailable', {'unit': paceUnit})
            : null,
      ),
      (
        score == null ? unavailable : '$score%',
        t('review.metric.accuracy'),
        t('draft.total_errors', {'count': checkpoint!['errors'] as int}),
        score == null ? t('practice.metrics.accuracy_unavailable') : null,
      ),
      (
        characters?.toString() ?? unavailable,
        countLabel('common.units.characters'),
        '',
        null,
      ),
      (
        words?.toString() ?? unavailable,
        countLabel('common.units.words'),
        '',
        null,
      ),
      (
        '${lineIndex.clamp(0, sentences.length)} / ${sentences.length}',
        t('common.units.sentences'),
        '',
        null,
      ),
    ];
    final columns = compact ? 3 : 6;
    return card(
      LayoutBuilder(
        builder: (context, constraints) => Wrap(
          spacing: 5,
          runSpacing: 13,
          children: [
            for (final (value, name, detail, description) in metrics)
              SizedBox(
                width: (constraints.maxWidth - (columns - 1) * 5) / columns,
                child: Column(
                  children: [
                    title(value, size: 16, semanticsLabel: description),
                    label(name, size: 12),
                    if (detail.isNotEmpty) label(detail, size: 12),
                  ],
                ),
              ),
          ],
        ),
      ),
      padding: const EdgeInsets.all(10),
    );
  }

  double get reviewTabsStart {
    final heading = reviewState.headingKey.currentContext?.findRenderObject();
    return heading is RenderBox && heading.hasSize ? heading.size.height : 0;
  }

  void switchReviewTab(ReviewTab tab) {
    final state = reviewState;
    if (state.tab == tab) return;
    final offset = scrollOffset;
    final start = reviewTabsStart;
    final pinned = offset >= start;
    state.tabScroll[state.tab] = (
      offset: pinned ? offset - start : offset,
      pinned: pinned,
    );
    final next = state.tabScroll[tab] ?? (offset: 0.0, pinned: false);
    final tabFocus = keyboardFocus ? reviewTabFocus[tab] : null;
    tabFocus?.unfocus();
    changeReview(() => state.tab = tab);
    bool currentTab() =>
        mounted &&
        identical(reviewState, state) &&
        state.tab == tab &&
        state.headingKey.currentContext != null &&
        scroll.hasClients;
    final binding = WidgetsBinding.instance;
    binding.addPostFrameCallback((_) {
      if (!currentTab()) return;
      final offset = next.offset + (next.pinned ? reviewTabsStart : 0);
      scroll.jumpTo(offset.clamp(0.0, scroll.position.maxScrollExtent));
      if (tabFocus == null) return;
      // Flutter moves the pinned header's semantics when its scroll position changes.
      binding.addPostFrameCallback((_) {
        if (currentTab()) tabFocus.requestFocus();
      });
      binding.ensureVisualUpdate();
    });
    if (tab == ReviewTab.word && state.words == null)
      unawaited(loadReviewWords());
  }

  Widget reviewPage(bool compact, EdgeInsets padding) {
    final next = nextCourseLesson;
    final archive = archivedPractice;
    final completionScroll = reviewState.portionCompletionScroll;
    final tabs = {
      ReviewTab.article: 'review.article_tab',
      ReviewTab.word: 'practice.word_tab',
      ReviewTab.grammar: 'practice.grammar_tab',
    };
    final results = switch (reviewState.tab) {
      ReviewTab.article => null,
      ReviewTab.word => reviewVocabulary(compact),
      ReviewTab.grammar => reviewGrammar(compact),
    };
    Widget section(
      Widget child, {
      Key? key,
      double top = 0,
      double bottom = 0,
    }) => Padding(
      key: key,
      padding: EdgeInsets.fromLTRB(padding.left, top, padding.right, bottom),
      child: Align(
        alignment: Alignment.topCenter,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: _reviewContentWidth),
          child: SizedBox(width: double.infinity, child: child),
        ),
      ),
    );
    final identity = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(lesson!['title'] as String, size: compact ? 23 : 32),
        if (archive == null)
          label(t('draft.complete'), color: palette.success)
        else ...[
          label(
            archiveStatus(archive),
            color: complete ? palette.success : dim,
          ),
          label(archiveMetadata(archive)),
        ],
      ],
    );
    final elements = ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 44),
      child: action(
        t('review.language_elements'),
        showPersonalElements,
        highlighted: true,
        focusNode: reviewElementsFocus,
      ),
    );
    final nextAction = next == null
        ? null
        : ConstrainedBox(
            constraints: const BoxConstraints(minWidth: 108, minHeight: 44),
            child: action(
              t('review.next_lesson'),
              () => unawaited(openNextCourseLesson(next)),
              primary: true,
              focusNode: reviewNextLessonFocus,
              semanticsLabel: t('review.next_lesson_named', {
                'title': next['title'] as String,
              }),
            ),
          );
    final heading = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (error.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: label(error, color: palette.error),
          ),
        reviewHeader(
          'review.title',
          () {
            if (completionScroll == null) {
              reviewLibrary();
            } else {
              final keyboard = keyboardFocus;
              changeReview(() {
                reviewState.portion = false;
                reviewState.portionCompletionScroll = null;
              });
              restoreScroll(
                completionScroll,
                keyboard ? portionReviewFocus : null,
              );
            }
          },
          backLabel: completionScroll == null
              ? 'draft.back_to_library'
              : 'common.back',
          backFocus: reviewBackFocus,
        ),
        if (compact) ...[
          identity,
          const SizedBox(height: 8),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [if (nextAction != null) nextAction, elements],
          ),
        ] else
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    identity,
                    if (nextAction != null) ...[
                      const SizedBox(height: 8),
                      nextAction,
                    ],
                  ],
                ),
              ),
              const SizedBox(width: 16),
              elements,
            ],
          ),
        const SizedBox(height: 14),
        if (!compact || reviewState.tab == ReviewTab.article) ...[
          reviewMetrics(compact),
          const SizedBox(height: 12),
        ],
      ],
    );
    final tabBar = card(
      Row(
        children: [
          for (final entry in tabs.entries)
            Expanded(
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 2),
                child: Semantics(
                  selected: reviewState.tab == entry.key,
                  child: action(
                    t(entry.value),
                    () => switchReviewTab(entry.key),
                    highlighted: reviewState.tab == entry.key,
                    focusNode: reviewTabFocus[entry.key],
                  ),
                ),
              ),
            ),
        ],
      ),
      padding: const EdgeInsets.all(3),
    );
    return CustomScrollView(
      controller: scroll,
      slivers: [
        SliverToBoxAdapter(
          child: section(
            heading,
            key: reviewState.headingKey,
            top: padding.top,
          ),
        ),
        PinnedHeaderSliver(
          child: ColoredBox(color: surface, child: section(tabBar)),
        ),
        if (results == null)
          SliverToBoxAdapter(
            child: section(
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  if (preferences.enabled('summary'))
                    split(compact, [readReviewPassage(compact), summaryPanel()])
                  else
                    readReviewPassage(compact),
                  if (archive == null && complete) ...[
                    const SizedBox(height: 10),
                    action(
                      t('mistakes.title'),
                      () => openMistakes(reviewMistakesFocus, current: true),
                      focusNode: reviewMistakesFocus,
                    ),
                  ],
                  if (archive == null && activeWork == null) ...[
                    const SizedBox(height: 12),
                    action(t('draft.restart'), () => mutate()),
                  ],
                ],
              ),
              top: 14,
              bottom: padding.bottom,
            ),
          )
        else ...[
          SliverToBoxAdapter(
            child: section(
              results.controls,
              top: 14,
              bottom: results.list == null ? padding.bottom : 0,
            ),
          ),
          if (results.list case final list?)
            if (results.source case final source?)
              reviewResultColumns(list, source, padding)
            else
              SliverToBoxAdapter(child: section(list, bottom: padding.bottom)),
        ],
      ],
    );
  }

  Widget reviewResultColumns(Widget list, Widget source, EdgeInsets padding) =>
      SliverLayoutBuilder(
        builder: (context, constraints) {
          final inset =
              ((constraints.crossAxisExtent -
                          padding.horizontal -
                          _reviewContentWidth) /
                      2)
                  .clamp(0.0, double.infinity);
          return SliverPadding(
            padding: padding.copyWith(
              left: padding.left + inset,
              top: 0,
              right: padding.right + inset,
            ),
            sliver: SliverCrossAxisGroup(
              slivers: [
                SliverToBoxAdapter(
                  child: Padding(
                    padding: const EdgeInsets.only(right: 8.5),
                    child: list,
                  ),
                ),
                SliverPadding(
                  padding: const EdgeInsets.only(left: 8.5),
                  sliver: SliverLayoutBuilder(
                    builder: (context, constraints) {
                      final height = constraints.viewportMainAxisExtent;
                      if (height < 220)
                        return SliverToBoxAdapter(child: source);
                      // The cross-axis group paints both children from its own origin.
                      final overlap = constraints.overlap.clamp(0.0, height);
                      final top = overlap > 0 ? overlap + 8 : 0.0;
                      return PinnedHeaderSliver(
                        child: Padding(
                          padding: EdgeInsets.only(top: top),
                          child: ConstrainedBox(
                            constraints: BoxConstraints(
                              maxHeight: (height - overlap - top - 12).clamp(
                                0.0,
                                height,
                              ),
                            ),
                            child: SingleChildScrollView(
                              primary: false,
                              child: source,
                            ),
                          ),
                        ),
                      );
                    },
                  ),
                ),
              ],
            ),
          );
        },
      );

  Widget reviewSourcePane(ReviewAnchor anchor, {int? point}) {
    final origin = ('review-pane', anchor, point);
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(t('review.original_sentence'), size: 17),
          const SizedBox(height: 14),
          ?dialogueSpeaker(sentences[anchor.sentence]['speaker']),
          reviewHighlightedSentence(
            anchor,
            style: const TextStyle(fontSize: 22, fontWeight: FontWeight.w600),
          ),
          const SizedBox(height: 14),
          action(
            t('review.view_article'),
            () => showOccurrence(origin),
            focusNode: focusForSourceOpener(origin),
          ),
        ],
      ),
      color: paper,
    );
  }

  Widget reviewGrammarExample(
    ReviewAnchor anchor,
    int point,
    String form,
    bool compact,
    bool selected,
  ) {
    final origin = ('review-grammar', anchor, point);
    final locate = ('review-grammar-locate', anchor, point);
    final sentence = sentences[anchor.sentence]['text'] as String;
    final names = {'form': form, 'sentence': sentence};
    void selectOccurrence(ReviewSourceOrigin? opener) {
      changeReview(() {
        reviewState.grammarPosition = (sentence: anchor.sentence, point: point);
      });
      if (opener != null) showOccurrence(opener);
    }

    return Row(
      children: [
        Expanded(
          child: Semantics(
            selected: selected,
            child: TextButton(
              style: TextButton.styleFrom(
                alignment: AlignmentDirectional.centerStart,
              ),
              focusNode:
                  focusForSourceOpener(origin) ??
                  (compact
                      ? focusForSourceOpener(('review-pane', anchor, point))
                      : null),
              onPressed: () => selectOccurrence(compact ? origin : null),
              child: reviewHighlightedSentence(
                anchor,
                semanticsLabel: t('review.grammar_source', names),
                style: selected
                    ? const TextStyle(decoration: TextDecoration.underline)
                    : null,
              ),
            ),
          ),
        ),
        Tooltip(
          message: t('practice.locate_source_sentence'),
          excludeFromSemantics: true,
          child: IconButton(
            color: dim,
            focusNode: focusForSourceOpener(locate),
            onPressed: () => selectOccurrence(locate),
            icon: Icon(
              Icons.chevron_right,
              semanticLabel: t('review.grammar_locate_source', names),
            ),
          ),
        ),
      ],
    );
  }

  String levelLabels(Json item) =>
      levelAssignments(item)
          .map((assignment) => levelLabel(assignment, locale, t))
          .toSet()
          .join(' · ');

  String classificationLabels(Json sense, {bool includeLevels = true}) => {
    ...dictionaryTagLabels(sense, t),
    if (includeLevels)
      ...levelAssignments(sense)
          .map((assignment) => levelLabel(assignment, locale, t)),
  }.join(' · ');

  ({List<Widget> controls, bool Function(Json) matches}) reviewLevelFilters(
    Iterable<Json> entries, {
    required bool grammar,
  }) {
    final selected = grammar
        ? reviewState.grammarLevels
        : reviewState.wordLevels;
    final choices = <String, Map<String, Json>>{};
    for (final entry in entries) {
      for (final level in levelAssignments(entry)) {
        final options = choices.putIfAbsent(
          level['scheme'] as String,
          () => {},
        );
        options[levelKey(level)] = level;
      }
    }
    final active = selected.entries
        .where((entry) => choices[entry.key]?.containsKey(entry.value) ?? false)
        .toList();
    final captions = <String, List<(String, String)>>{};
    for (final entry in choices.entries) {
      final multipleSources =
          {
            for (final level in entry.value.values)
              (level['source'], level['revision']),
          }.length >
          1;
      captions[entry.key] = [
        for (final option in entry.value.entries)
          (
            option.key,
            [
              levelLabel(option.value, locale, t),
              if (multipleSources) ...[
                option.value['sourceName'],
                option.value['edition'],
              ],
            ].join(' · '),
          ),
      ]..sort((left, right) => left.$2.compareTo(right.$2));
    }
    return (
      controls: [
        for (final scheme in levelSchemes)
          if (choices[scheme] case final options?)
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 320),
              child: select(
                name: t('review.classification.$scheme'),
                expanded: true,
                value: options.containsKey(selected[scheme])
                    ? selected[scheme]!
                    : '',
                options: [
                  DropdownMenuItem(value: '', child: Text(t('common.all'))),
                  for (final (key, text) in captions[scheme]!)
                    DropdownMenuItem(
                      value: key,
                      child: Text(
                        text,
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                ],
                onChanged: (value) => changeReview(() {
                  selected[scheme] = value ?? '';
                }),
              ),
            ),
      ],
      matches: (item) => active.every(
        (entry) => levelAssignments(item).any(
          (level) =>
              level['scheme'] == entry.key && levelKey(level) == entry.value,
        ),
      ),
    );
  }

  Set<(int, int)> mistypedUnits() => {
    for (final pair in checkpoint?['mistyped'] as List? ?? const [])
      (pair[0] as int, pair[1] as int),
  };

  ReviewAnchor reviewWordAnchor(ReviewWord word) {
    if (word.id.isNotEmpty && reviewState.filter == ReviewFilter.mistyped) {
      final mistakes = mistypedUnits();
      for (final anchor in word.occurrences) {
        if (mistakes.contains((anchor.sentence, anchor.start))) return anchor;
      }
    }
    return word.occurrences.first;
  }

  _ReviewResults reviewVocabulary(bool compact) {
    if (reference == null) {
      return (
        controls: label(t('review.reference_required')),
        list: null,
        source: null,
      );
    }
    if (reviewState.wordsFailed) {
      return (
        controls: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            label(t('review.vocabulary_failed')),
            action(t('draft.reload'), loadReviewWords),
          ],
        ),
        list: null,
        source: null,
      );
    }
    final available = reviewState.words;
    if (available == null)
      return (controls: label(t('draft.loading')), list: null, source: null);
    final filters = {
      ReviewFilter.all: 'common.all',
      ReviewFilter.unfamiliar: 'review.unfamiliar_words',
      ReviewFilter.mistyped: 'review.mistyped_words',
    };
    final mistakes = mistypedUnits();
    final options = <String, Set<String>>{};
    for (final word in available) {
      for (final tag in dictionaryTags(word.sense)) {
        final axis = tag['axis'] as String;
        options.putIfAbsent(axis, () => {}).add(tag['value'] as String);
      }
    }
    final hasNouns = options['partOfSpeech']?.contains('noun') ?? false;
    final nounsOnly =
        hasNouns && reviewState.classifications['partOfSpeech'] == 'noun';
    final chosen = reviewState.classifications.entries.where(
      (entry) => options[entry.key]?.contains(entry.value) ?? false,
    );
    final levels = reviewLevelFilters(
      available.map((word) => word.sense),
      grammar: false,
    );
    final shown = available.where((word) {
      final included = switch (reviewState.filter) {
        ReviewFilter.all => true,
        ReviewFilter.unfamiliar => word.unfamiliar,
        ReviewFilter.mistyped => word.occurrences.any(
          (anchor) => mistakes.contains((anchor.sentence, anchor.start)),
        ),
      };
      return included &&
          levels.matches(word.sense) &&
          chosen.every(
            (entry) => dictionaryTags(word.sense).any(
              (tag) => tag['axis'] == entry.key && tag['value'] == entry.value,
            ),
          );
    }).toList();
    final selected =
        shown.where((word) => word.id == reviewState.wordId).firstOrNull ??
        shown.firstOrNull;
    final list = Column(
      children: [
        for (final word in shown)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: card(
              ListTile(
                selected: !compact && identical(word, selected),
                focusNode:
                    reviewState.detailOpener == (word: word.id, row: true)
                    ? wordDetailOpenerFocus
                    : null,
                title: Wrap(
                  spacing: 10,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    title(word.sense['headword'] as String, size: 18),
                    if (preferences.showWordReading(
                          lesson!['target'] as String,
                        ) &&
                        (word.sense['reading'] as String).isNotEmpty)
                      label(word.sense['reading'] as String, size: 13),
                  ],
                ),
                subtitle: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      word.sense['source'] == ''
                          ? t('review.no_definition')
                          : word.sense['gloss'] as String,
                    ),
                    if (classificationLabels(word.sense) case final String names
                        when names.isNotEmpty)
                      label(names, size: 13),
                  ],
                ),
                onTap: compact
                    ? () => showWordDetail(word, viaRow: true)
                    : () => changeReview(() {
                        reviewState.wordId = word.id;
                      }),
                trailing: IconButton(
                  onPressed: () => showWordDetail(word),
                  color: accent,
                  icon: const Icon(Icons.chevron_right),
                  focusNode:
                      (compact && identical(word, selected)
                          ? focusForSourceOpener((
                              'review-pane',
                              reviewWordAnchor(word),
                              null,
                            ))
                          : null) ??
                      (reviewState.detailOpener == (word: word.id, row: false)
                          ? wordDetailOpenerFocus
                          : null),
                  tooltip: t('a11y.view_item', {
                    'item': word.sense['headword'] as String,
                  }),
                ),
              ),
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 3),
            ),
          ),
      ],
    );
    final controls = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Semantics(
          container: true,
          explicitChildNodes: true,
          label: t('review.word_filter'),
          child: Wrap(
            spacing: 6,
            runSpacing: 6,
            children: [
              for (final entry in filters.entries) ...[
                Semantics(
                  selected:
                      entry.key == reviewState.filter &&
                      (entry.key != ReviewFilter.all || !nounsOnly),
                  child: action(
                    t(entry.value),
                    () => changeReview(() {
                      reviewState.filter = entry.key;
                      if (entry.key == ReviewFilter.all && nounsOnly) {
                        reviewState.classifications.remove('partOfSpeech');
                      }
                    }),
                    highlighted:
                        entry.key == reviewState.filter &&
                        (entry.key != ReviewFilter.all || !nounsOnly),
                    focusNode: entry.key == reviewState.filter
                        ? reviewWordFilterFocus
                        : null,
                  ),
                ),
                if (entry.key == ReviewFilter.all && hasNouns)
                  Semantics(
                    container: true,
                    toggled: nounsOnly,
                    child: action(
                      t('review.classification.noun'),
                      () => changeReview(() {
                        if (nounsOnly) {
                          reviewState.classifications.remove('partOfSpeech');
                        } else {
                          reviewState.classifications['partOfSpeech'] = 'noun';
                        }
                      }),
                      highlighted: nounsOnly,
                    ),
                  ),
              ],
            ],
          ),
        ),
        const SizedBox(height: 12),
        if (options.isNotEmpty || levels.controls.isNotEmpty) ...[
          Wrap(
            spacing: 12,
            runSpacing: 8,
            children: [
              for (final axis in _classificationAxes)
                if (options[axis] case final values?)
                  select(
                    name: t('review.classification.$axis'),
                    value: values.contains(reviewState.classifications[axis])
                        ? reviewState.classifications[axis]!
                        : '',
                    options: [
                      DropdownMenuItem(value: '', child: Text(t('common.all'))),
                      for (final value
                          in values.toList()..sort(
                            (left, right) => axis == 'publisherGrade'
                                ? _publisherGrades
                                      .indexOf(left)
                                      .compareTo(
                                        _publisherGrades.indexOf(right),
                                      )
                                : t('review.classification.$left').compareTo(
                                    t('review.classification.$right'),
                                  ),
                          ))
                        DropdownMenuItem(
                          value: value,
                          child: Text(t('review.classification.$value')),
                        ),
                    ],
                    onChanged: (value) => changeReview(() {
                      reviewState.classifications[axis] = value ?? '';
                    }),
                  ),
              ...levels.controls,
            ],
          ),
          const SizedBox(height: 12),
        ],
        if (selected == null) label(t('review.no_words')),
      ],
    );
    return (
      controls: controls,
      list: selected == null ? null : list,
      source: compact || selected == null
          ? null
          : reviewSourcePane(reviewWordAnchor(selected)),
    );
  }

  ReviewAnchor grammarAnchor(Json point, int line) {
    final range = point['anchor'] as List;
    return (sentence: line, start: range[0] as int, end: range[1] as int);
  }

  _ReviewResults reviewGrammar(bool compact) {
    final levels = reviewLevelFilters(
      sentences.expand((sentence) => objects(sentence['grammar'])),
      grammar: true,
    );
    final groups = <(String, String), List<(Json, ReviewAnchor, int)>>{};
    final eligibleLines = <int>[];
    final noteSentences = <int>{};
    for (final (index, sentence) in sentences.indexed) {
      final grammar = objects(sentence['grammar']);
      if (grammar.isNotEmpty) eligibleLines.add(index);
      if (reviewState.sentenceFilter != null &&
          reviewState.sentenceFilter != index) {
        continue;
      }
      for (final (pointIndex, point) in grammar.indexed) {
        if (!levels.matches(point)) continue;
        noteSentences.add(index);
        final key = (
          point['source'] as String,
          (point['constructionId'] ?? point['form']) as String,
        );
        groups.putIfAbsent(key, () => []).add((
          point,
          grammarAnchor(point, index),
          pointIndex,
        ));
      }
    }
    final selected =
        groups.values
            .expand((group) => group)
            .where(
              (entry) =>
                  (sentence: entry.$2.sentence, point: entry.$3) ==
                  reviewState.grammarPosition,
            )
            .firstOrNull ??
        groups.values.firstOrNull?.first;
    final request = contextualRequest(reviewAnchor: selected?.$2);
    contextualCards.syncReviewNotes(request, noteSentences.toList());
    contextualCards.sync(request);
    final contextual = contextualCards.resultFor(request);
    if (eligibleLines.isEmpty)
      return (
        controls: label(t('review.no_grammar')),
        list: null,
        source: null,
      );
    final list = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final entry in groups.entries)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: card(
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  title(entry.value.first.$1['form'] as String, size: 17),
                  if (levelLabels(entry.value.first.$1) case final names
                      when names.isNotEmpty)
                    label(names, size: 12),
                  for (final (point, anchor, pointIndex) in entry.value) ...[
                    if (object(point['explanation'])[reference]
                        case final String explanation)
                      Text(explanation),
                    if ((contextualCards.reviewGrammarNote(
                              anchor.sentence,
                              pointIndex,
                            ) ??
                            grammarContext(
                              contextual,
                              anchor.sentence,
                              pointIndex,
                            ))
                        case final String note)
                      modelContext(note),
                    reviewGrammarExample(
                      anchor,
                      pointIndex,
                      point['form'] as String,
                      compact,
                      selected?.$2 == anchor && selected?.$3 == pointIndex,
                    ),
                    TextButton(
                      onPressed: () =>
                          showPersonalGrammar(anchor.sentence, pointIndex),
                      child: Text(t('favorites.view_grammar')),
                    ),
                    if (selected?.$2 == anchor && selected?.$3 == pointIndex)
                      contextualAction(contextual, showPending: true),
                  ],
                  reviewGrammarSource(entry.value.first.$1),
                ],
              ),
              padding: const EdgeInsets.all(12),
            ),
          ),
      ],
    );
    final quick = eligibleLines.length <= 2;
    final controls = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 12,
          runSpacing: 8,
          crossAxisAlignment: WrapCrossAlignment.end,
          children: [
            if (quick)
              Semantics(
                container: true,
                explicitChildNodes: true,
                label: t('review.grammar_filter'),
                child: Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    for (final index in <int?>[null, ...eligibleLines])
                      ChoiceChip(
                        label: Text(switch (index) {
                          null => t('common.all'),
                          0 => t('review.first_sentence'),
                          1 => t('review.second_sentence'),
                          final int index => t('review.sentence_number', {
                            'number': index + 1,
                          }),
                        }),
                        showCheckmark: false,
                        shape: const StadiumBorder(),
                        selectedColor: tint,
                        backgroundColor: palette.panel,
                        selected: reviewState.sentenceFilter == index,
                        onSelected: (_) => changeReview(() {
                          reviewState.sentenceFilter = index;
                        }),
                      ),
                  ],
                ),
              )
            else
              select(
                name: t('review.grammar_filter'),
                value: reviewState.sentenceFilter?.toString() ?? '',
                options: [
                  DropdownMenuItem(value: '', child: Text(t('common.all'))),
                  for (final index in eligibleLines)
                    DropdownMenuItem(
                      value: '$index',
                      child: Text(
                        t('review.sentence_number', {'number': index + 1}),
                      ),
                    ),
                ],
                onChanged: (value) => changeReview(() {
                  reviewState.sentenceFilter = int.tryParse(value ?? '');
                }),
              ),
            for (final control in levels.controls)
              if (quick)
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 140),
                  child: control,
                )
              else
                control,
          ],
        ),
        const SizedBox(height: 12),
        if (selected == null) label(t('review.no_matching_grammar')),
      ],
    );
    return (
      controls: controls,
      list: selected == null ? null : list,
      source: compact || selected == null
          ? null
          : reviewSourcePane(selected.$2, point: selected.$3),
    );
  }

  Widget reviewGrammarSource(Json point) {
    final id = point['source'] as String;
    final evidence = point['evidence'] as Map?;
    final metadata = sources[id] as Map?;
    final name = metadata?['name'] as String?;
    final caption = name == null
        ? null
        : [
            name,
            evidence?['edition'],
            evidence?['locator'],
          ].whereType<String>().join(' · ');
    return source(id, caption: caption);
  }

  Widget reviewSheet(List<Widget> children, {double maxWidth = 760}) => Align(
    alignment: Alignment.topLeft,
    child: ConstrainedBox(
      constraints: BoxConstraints(maxWidth: maxWidth),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: children,
      ),
    ),
  );

  Widget reviewWordDetail(ReviewWord word) {
    final sense = word.sense;
    final evidence = sense['classifications'] as Map?;
    final saved = reviewState.favorite?['snapshot'] as Map?;
    final savedClassifications = saved?['classifications'] as Map?;
    final savedEdition = savedClassifications?['edition'];
    final classifications = classificationLabels(
      evidence != null || savedClassifications == null ? sense : object(saved),
      includeLevels: false,
    );
    final first = reviewWordAnchor(word);
    final suggested = contextualWord(first.sentence, first.start);
    final unit = objects(sentences[first.sentence]['units'])[first.start];
    final targetLanguage = lesson!['target'] as String;
    final showReading = preferences.showWordReading(targetLanguage);
    final sourceForm =
        unit['japaneseLexical'] == null || sense['headword'] == unit['text'];
    final linked = reviewState.favorite?['lexicalSeed'] as Map?;
    final dictionarySense =
        sense['source'] == 'editorial' || sense['source'] == ''
        ? (linked?['sense'] as Map?)
        : sense;
    final transport = reviewSelection() ?? selection;
    final LexicalRelationSeed lexicalSeed = (
      trackId: transport?['trackId'] as String?,
      source: dictionarySense?['source'] as String?,
      entry: dictionarySense?['entry'] as String?,
      surface: (sourceForm ? unit['text'] : sense['headword']) as String?,
    );
    final lexical = reviewState.detailRelations;
    final pronunciation = targetLanguage == 'ja' && sourceForm
        ? romanization(unit)
        : null;
    final occurrences = <ReviewAnchor>{first, ...word.occurrences};
    final selected = selection;
    if (word.id.isEmpty &&
        unit['japaneseLexical'] != null &&
        selected != null) {
      for (final anchor in objects(
        reviewState.favorite?['anchors'] ?? const [],
      )) {
        final saved = object(anchor['selection']);
        final sentence = anchor['sentence'] as int;
        final start = (anchor['units'] as List).first as int;
        if (anchor['available'] != false &&
            saved['lessonId'] == selected['lessonId'] &&
            saved['revision'] == selected['revision'] &&
            sentence >= 0 &&
            sentence < sentences.length &&
            start >= 0 &&
            start < objects(sentences[sentence]['units']).length) {
          occurrences.add((sentence: sentence, start: start, end: start + 1));
        }
      }
    }
    return reviewSheet([
      reviewHeader('review.word_detail_title', () {
        final keyboard = keyboardFocus;
        final excluded =
            word.id.isNotEmpty &&
            reviewState.filter == ReviewFilter.unfamiliar &&
            !word.unfamiliar;
        changeReview(() => reviewState.detail = null);
        restoreScroll(
          reviewState.detailScroll,
          keyboard
              ? (excluded ? reviewWordFilterFocus : wordDetailOpenerFocus)
              : null,
        );
        if (!keyboard) focusPractice();
      }, backFocus: wordDetailBackFocus),
      card(
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Expanded(
                  child: Wrap(
                    spacing: 12,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      title(sense['headword'] as String),
                      if (showReading &&
                          (sense['reading'] as String).isNotEmpty)
                        label(sense['reading'] as String),
                    ],
                  ),
                ),
                if (canSpeakAt(first.sentence, unit: first.start))
                  reviewSpeaker(
                    t('a11y.read_word', {'word': unit['text'] as String}),
                    () => playReviewAudio(first, word: true),
                  ),
              ],
            ),
            if (sense['source'] == '' ||
                (sense['gloss'] as String).isNotEmpty) ...[
              const SizedBox(height: 8),
              Text(
                sense['source'] == ''
                    ? t('review.no_definition')
                    : sense['gloss'] as String,
              ),
            ],
            WordFormDetails(
              form:
                  reviewState.favorite?['wordOccurrence'] as Map? ??
                  {'form': unit['text'], 'reading': unit['reading']},
              headword: sense['headword'] as String,
              reading: sense['reading'] as String?,
              language: targetLanguage,
              t: t,
              accent: accent,
              showReading: showReading,
              pronunciation: pronunciation,
            ),
            if (classifications.isNotEmpty) label(classifications),
            if (sense['source'] != '' && sense['source'] != 'editorial')
              Wrap(
                spacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  source(sense['source'] as String),
                  if ((evidence?['edition'] ??
                          (savedClassifications?['source'] == sense['source']
                              ? savedEdition
                              : null))
                      case final String edition)
                    label(edition, size: 12),
                ],
              )
            else if (savedClassifications != null && classifications.isNotEmpty)
              label(
                [
                  savedClassifications['sourceName'] ??
                      savedClassifications['source'],
                  savedClassifications['edition'],
                ].whereType<String>().join(' · '),
                size: 12,
              ),
            if (sense['locator'] case final String locator)
              label(t('review.source_locator', {'locator': locator}), size: 12),
            for (final assignment in levelAssignments(sense))
              label(levelCitation(assignment, locale, t), size: 12),
            if (suggested != null && sameSense(sense, suggested.sense))
              if (suggested.note case final String note)
                modelContext(note)
              else
                label(t('analysis.local_sense'), size: 12),
            contextualAction(
              contextualCards.resultFor(contextualRequest()),
              showPending: true,
            ),
          ],
        ),
      ),
      const SizedBox(height: 12),
      ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 44),
        child: IntrinsicHeight(
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Expanded(
                child: Semantics(
                  label: t(
                    reviewState.favorite?['favorite'] == true
                        ? 'a11y.unfavorite_word'
                        : 'a11y.favorite_word',
                    {'word': sense['headword'] as String},
                  ),
                  selected: reviewState.favorite?['favorite'] == true,
                  child: action(
                    t(
                      reviewState.favorite?['favorite'] == true
                          ? 'favorites.remove'
                          : 'favorites.save',
                    ),
                    reviewState.savingFavorite || reviewState.favorite == null
                        ? null
                        : flipPersonalFavorite,
                    highlighted: true,
                  ),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: action(t('favorites.edit_note'), () {
                  final target = personalWordTarget();
                  if (target != null) showPersonalNote(target);
                }, focusNode: reviewNoteFocus),
              ),
            ],
          ),
        ),
      ),
      if (word.id.isNotEmpty) ...[
        const SizedBox(height: 8),
        Semantics(
          selected: word.unfamiliar,
          child: action(
            t(
              word.unfamiliar
                  ? 'review.remove_unfamiliar'
                  : 'review.mark_unfamiliar',
            ),
            reviewState.saving ? null : () => setUnfamiliar(word),
          ),
        ),
      ],
      LexicalRelationsSection(
        engine: engine,
        t: t,
        targetLanguage: targetLanguage,
        seed: lexicalSeed,
        sourceAttribution: (id, citation) => source(id, caption: citation),
        loaded: lexical?.word == word && lexical?.seed == lexicalSeed
            ? lexical!.data
            : null,
        onLoaded: (data) {
          if (identical(reviewState.detail, word)) {
            reviewState.detailRelations = (
              word: word,
              seed: lexicalSeed,
              data: data,
            );
          }
        },
        focusNodeFor: (index) => reviewState.detailRelationOpener == index
            ? wordRelationFocus
            : null,
        onRelatedSense: (track, link, index) {
          reviewState.detailRelationOpener = index;
          openPersonal((
            kind: 'item',
            target: relatedDictionaryTarget(
              track,
              object(link['relatedSense']),
              transport?['trackId'] == track ? transport : null,
            ),
            selection: null,
            title: null,
            incomingRelation: link,
          ), returnFocus: keyboardFocus ? wordRelationFocus : null);
        },
      ),
      const SizedBox(height: 16),
      title(t('review.source_articles'), size: 17),
      const SizedBox(height: 8),
      card(
        Column(
          children: [
            for (final anchor in occurrences) reviewWordSource(anchor),
          ],
        ),
        padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 3),
      ),
    ], maxWidth: readingDetailWidth);
  }

  List<String>? reviewSourceSpan(ReviewAnchor anchor) {
    final observed = sentences[anchor.sentence];
    final units = objects(observed['units']);
    String text(Iterable<Json> slice) =>
        slice.map((unit) => unit['text']).join();
    final parts = [
      text(units.take(anchor.start)),
      text(units.skip(anchor.start).take(anchor.end - anchor.start)),
      text(units.skip(anchor.end)),
    ];
    return parts.join() == observed['text'] ? parts : null;
  }

  Widget reviewHighlightedSentence(
    ReviewAnchor anchor, {
    TextStyle? style,
    String? semanticsLabel,
  }) {
    final span = reviewSourceSpan(anchor);
    if (span == null) {
      return Text(
        sentences[anchor.sentence]['text'] as String,
        style: style,
        semanticsLabel: semanticsLabel,
      );
    }
    return Text.rich(
      TextSpan(
        children: [
          TextSpan(text: span[0]),
          TextSpan(
            text: span[1],
            style: TextStyle(
              color: ink,
              backgroundColor: tint,
              fontWeight: FontWeight.bold,
            ),
          ),
          TextSpan(text: span[2]),
        ],
      ),
      style: style,
      semanticsLabel: semanticsLabel,
    );
  }

  Widget reviewWordSource(ReviewAnchor anchor) {
    final origin = ('word-detail', anchor, null);
    return ListTile(
      focusNode: focusForSourceOpener(origin),
      title: Text(
        lesson!['title'] as String,
        style: const TextStyle(fontWeight: FontWeight.w600),
      ),
      subtitle: reviewHighlightedSentence(anchor),
      trailing: Icon(Icons.chevron_right, color: accent),
      onTap: () => showOccurrence(origin),
    );
  }

  Widget reviewOccurrence(ReviewAnchor anchor, bool compact) {
    final first = (anchor.sentence - 5).clamp(0, anchor.sentence);
    final last = (anchor.sentence + 6).clamp(first, sentences.length);
    final parts = reviewSourceSpan(anchor);
    final lines =
        reviewState.occurrenceContext ??
        [
          for (var index = first; index < last; index++)
            {
              'text': sentences[index]['text'],
              'speaker': sentences[index]['speaker'],
              'highlighted': index == anchor.sentence,
              if (index == anchor.sentence && parts != null) 'span': parts,
            },
        ];
    final sheet = reviewSheet([
      reviewHeader(
        'review.article_source_sentence',
        () => closeOccurrence(compact: compact),
      ),
      title(lesson!['title'] as String, size: 20),
      Wrap(
        spacing: 8,
        children: [
          if ((lesson!['author'] as String).isNotEmpty)
            label(lesson!['author'] as String),
          articleAttribution(lesson!),
        ],
      ),
      const SizedBox(height: 14),
      card(
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            for (final (index, line) in lines.indexed) ...[
              ?dialogueSpeaker(
                line['speaker'],
                index == 0 || line['highlighted'] == true
                    ? null
                    : lines[index - 1]['speaker'],
              ),
              if (line['highlighted'] != true)
                Padding(
                  padding: const EdgeInsets.all(8),
                  child: Text(
                    line['text'] as String,
                    style: const TextStyle(fontSize: 18),
                  ),
                )
              else
                Row(
                  key: reviewState.anchorKey,
                  children: [
                    Expanded(
                      child: MergeSemantics(
                        child: Focus(
                          focusNode: sourceSentenceFocus,
                          skipTraversal: true,
                          child: ListenableBuilder(
                            listenable: sourceSentenceFocus,
                            builder: (_, child) => Container(
                              padding: const EdgeInsets.all(8),
                              decoration: BoxDecoration(
                                color: tint,
                                border: Border.all(
                                  color: sourceSentenceFocus.hasFocus
                                      ? accent
                                      : Colors.transparent,
                                  width: 2,
                                ),
                                borderRadius: BorderRadius.circular(7),
                              ),
                              child: child,
                            ),
                            child: Text.rich(
                              TextSpan(
                                text: line['span'] == null
                                    ? line['text'] as String
                                    : null,
                                children: [
                                  if (line['span'] case final List span) ...[
                                    TextSpan(text: span[0] as String),
                                    TextSpan(
                                      text: span[1] as String,
                                      style: const TextStyle(
                                        fontWeight: FontWeight.bold,
                                      ),
                                    ),
                                    TextSpan(text: span[2] as String),
                                  ],
                                ],
                              ),
                              style: const TextStyle(fontSize: 18),
                            ),
                          ),
                        ),
                      ),
                    ),
                    if (canSpeakAt(anchor.sentence))
                      reviewSpeaker(
                        t('a11y.read_original_sentence'),
                        () => playReviewAudio(anchor),
                      ),
                  ],
                ),
            ],
          ],
        ),
        color: paper,
        minHeight: 170,
      ),
      const SizedBox(height: 12),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          action(
            t('review.open_article_overview'),
            openReviewOverview,
            focusNode: sourceOverviewFocus,
          ),
          action(t('favorites.edit_note'), () {
            final selected = reviewSelection() ?? selection;
            if (selected != null)
              showPersonalNote({
                'kind': 'sentence',
                'selection': selected,
                'sentence': anchor.sentence,
              });
          }, focusNode: reviewNoteFocus),
        ],
      ),
    ], maxWidth: readingDetailWidth);
    return FocusTraversalGroup(
      policy: WidgetOrderTraversalPolicy(),
      child: sheet,
    );
  }
}
