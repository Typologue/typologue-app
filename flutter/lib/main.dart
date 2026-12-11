import 'dart:async';
import 'dart:convert';
import 'dart:js_interop';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show RenderAbstractViewport;
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:web/web.dart' as web;

import 'article_import.dart';
import 'article_overview.dart';
import 'appearance.dart';
import 'backup.dart';
import 'bridge.dart';
import 'choice_picker.dart';
import 'contextual_cards.dart';
import 'daily_study.dart';
import 'discover_source_dialog.dart';
import 'feed_settings.dart';
import 'input_preview.dart';
import 'kanji_reference.dart';
import 'language_picker.dart';
import 'lexical_relations.dart';
import 'mistakes.dart';
import 'passage_analysis.dart';
import 'passage_caret.dart';
import 'personal.dart';
import 'levels.dart';
import 'preferences.dart';
import 'reading.dart';
import 'remote_llm.dart';
import 'resource_recovery.dart';
import 'resource_transfer.dart';
import 'portion_sheet.dart';
import 'sentence_translation.dart';
import 'shortcuts.dart';
import 'speaker_button.dart';
import 'speech.dart';
import 'storage.dart';
import 'study_grammar_list.dart';

part 'review.dart';
part 'practice_archive.dart';
part 'portion_activation.dart';

typedef SettingsReturn = ({String page, double scroll, bool keyboard});

enum _LibraryArticleAction { open, edit, importText, search }

typedef LibraryArticleSource = ({
  String page,
  _LibraryArticleAction action,
  _DiscoverKind? kind,
  Object? id,
  Object? revision,
  bool inPreview,
});

bool hasStartedPractice(Json checkpoint) =>
    (checkpoint['sequence'] as int) > 0 ||
    (checkpoint['sessionId'] as String?)?.isNotEmpty == true;

class PortionPreviewState {
  PortionPreviewState(
    this.address,
    this.from,
    this.returnScroll, {
    this.resumeExisting = false,
    this.nextUnread = false,
    this.returnSource,
  });

  final Json address;
  final String from;
  final double returnScroll;
  final bool resumeExisting;
  final bool nextUnread;
  final LibraryArticleSource? returnSource;
  Json? data;
  bool loading = false;
  bool progressRefreshed = false;
  Object? windowRequest;
  int windowShift = 0;
  PortionReadingAnchor? initialAnchor;
  String? bilingual;
  final versions = <String, Map<int, Json>>{};
  List<int> visible = const [];
  Timer? translationTimer;
  int translationRequest = 0;
  String? translationViewId;
  Future<dynamic>? translationCall;
  bool choosingReference = false;
  PortionProposal? proposal;
}

class PortionProposal {
  PortionProposal(this.id, this.deterministic);

  final String id;
  final Json deterministic;
  bool edited = false;
  Json? range;
  Timer? timer;
}

typedef ActiveWork = ({Json address, int characters, String? chapter});
typedef _PracticeRecovery = ({
  Json selection,
  Json previous,
  int? elapsedMs,
  bool retainAfterPause,
});
typedef _PracticeEdit = ({
  Object id,
  String operation,
  String? key,
  int timestamp,
});
typedef _TypingError = ({
  Json selection,
  Object? session,
  int sentence,
  int unit,
});
typedef _KanjiWordAddress = ({
  String? packId,
  int? packRevision,
  Json selection,
  int sentence,
  int unit,
});

enum _DiscoverKind { lesson, work, feed }

const _customImportsSource = 'local:imports';

String _discoverFilterKey(String source) => switch (source) {
  'local-text' || 'local-file' || 'local-url' => _customImportsSource,
  _ => source,
};

class _DiscoverPreview {
  _DiscoverPreview(this.kind, this.item, this.target);

  final _DiscoverKind kind;
  final Json item;
  final String target;
  Json? request;
  Json? data;
  bool failed = false;

  bool includes(_DiscoverKind candidate, Json row) =>
      candidate == kind &&
      (kind == _DiscoverKind.feed
          ? row['sourceId'] == item['sourceId'] &&
                row['itemId'] == item['itemId']
          : row['id'] == item['id'] && row['revision'] == item['revision']);
}

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final catalogs = <String, Json>{};
  for (final locale in ['en', 'zh-CN']) {
    catalogs[locale] = object(
      jsonDecode(await rootBundle.loadString('assets/i18n/$locale.json')),
    );
  }
  final kanjiComponents = object(
    jsonDecode(await rootBundle.loadString('assets/kanji-components.json')),
  );
  runApp(Typologue(catalogs, kanjiComponents));
}

class Typologue extends StatefulWidget {
  const Typologue(this.catalogs, this.kanjiComponents, {super.key});

  final Map<String, Json> catalogs;
  final Json kanjiComponents;

  @override
  State<Typologue> createState() => _TypologueState();
}

class _TypologueState extends State<Typologue> with WidgetsBindingObserver {
  static final _ideograph = RegExp(r'\p{Script=Han}', unicode: true);
  final engine = Engine();
  late final contextualCards = ContextualCards(engine, () {
    if (mounted) setState(() {});
  });
  late final passageAnalysis = PassageAnalysis(
    engine,
    passageAnalysisRequest,
    refreshPreparedPassage,
  );
  final preparedTranslation = ValueNotifier<int>(0);
  late final JSFunction passageVisibilityChanged = ((web.Event _) {
    passageAnalysis.sync();
    scheduleStorageRefresh();
  }).toJS;
  final practiceFocus = FocusNode(skipTraversal: true);
  final inputFocus = FocusNode();
  final modeFocus = FocusNode();
  final lookupFocus = FocusNode();
  final closeLookupFocus = FocusNode();
  final sourceSentenceFocus = FocusNode();
  final sourceReturnFocus = FocusNode();
  final sourceOverviewFocus = FocusNode();
  final overviewBackFocus = FocusNode();
  final reviewBackFocus = FocusNode();
  final reviewNextLessonFocus = FocusNode();
  final reviewElementsFocus = FocusNode();
  final libraryMistakesFocus = FocusNode();
  final reviewMistakesFocus = FocusNode();
  final portionMistakesFocus = FocusNode();
  final reviewTabFocus = {for (final tab in ReviewTab.values) tab: FocusNode()};
  final wordDetailBackFocus = FocusNode();
  final wordDetailOpenerFocus = FocusNode();
  final reviewNoteFocus = FocusNode();
  final wordRelationFocus = FocusNode();
  final reviewWordFilterFocus = FocusNode();
  final archiveRowFocus = FocusNode();
  final libraryReviewRowFocus = FocusNode();
  final portionReviewFocus = FocusNode();
  final portionNextFocus = FocusNode();
  final portionBackFocus = FocusNode();
  final portionBeginFocus = FocusNode();
  final libraryArticleCallerFocus = FocusNode();
  final portionChapterFocus = FocusNode();
  final portionEarlierFocus = FocusNode();
  final portionLaterFocus = FocusNode();
  final portionSetupBackFocus = FocusNode();
  final portionReferencesFocus = FocusNode();
  final portionBilingualFocus = FocusNode();
  final sentenceTabFocus = FocusNode();
  final studyReferenceFocus = FocusNode();
  FocusNode? lookupReturnFocus;
  final analysisSettingsFocus = FocusNode();
  final analysisSettingsBackFocus = FocusNode();
  final modelRoutingFocus = FocusNode();
  final apiProfilesFocus = FocusNode();
  List<Json> remoteProfilesSummary = const [];
  Json taskRoutingSummary = defaultRoutingConfig();
  SettingsReturn? remoteLlmReturn;
  FocusNode? remoteLlmReturnFocus;
  final Map<String, ({bool loading, Json? result, String? error})>
  wordSpellingLookups = {};
  final referenceSettingsFocus = FocusNode();
  final referenceSettingsBackFocus = FocusNode();
  final settingsResourcesFocus = FocusNode();
  final settingsResourcesBackFocus = FocusNode();
  final shortcutSettingsFocus = FocusNode();
  final shortcutBackFocus = FocusNode();
  final typingStatisticsSettingsFocus = FocusNode();
  final typingStatisticsBackFocus = FocusNode();
  final settingsLanguageFocus = FocusNode();
  final shortcutRows = {
    for (final action in shortcutActions.keys) action: FocusNode(),
  };
  double shortcutSettingsScroll = 0;
  double typingStatisticsSettingsScroll = 0;
  final dailySettingsFocus = FocusNode();
  final dailySettingsBackFocus = FocusNode();
  SettingsReturn? dailyReturn;
  int dailyEditorVisit = 0;
  bool dailyTargetSaving = false;
  final discoverSearch = TextEditingController();
  final discoverFilterFocus = FocusNode();
  final discoverSourceChoices = ValueNotifier<Map<String, String>>(const {});
  bool discoverSourceDialogOpen = false;
  final feedSettingsFocus = FocusNode();
  final offlineCopyFocus = FocusNode();
  String? offlineFocusArticle;
  final offlineDownloads = <String, String?>{};
  String discoverSource = '';
  String? discoveryLanguage;
  int discoveryRequest = 0;
  int feedSnapshotVersion = 0;
  List<Json> discoverFeeds = [];
  List<Json> discoverArticles = [];
  Map<(String, String, int), Json> discoverDetails = {};
  _DiscoverPreview? discoverPreview;
  _DiscoverPreview? visibleDiscoverPreview;
  LibraryArticleSource? libraryArticleCaller;
  LibraryArticleSource? libraryOverviewSource;
  bool refreshingDiscovery = false;
  int failedFeeds = 0;
  String? pendingImportUrl;
  Json? pendingImportFeed;
  Json? pendingArticleEdit;
  String? pendingArticleTitle;
  String? pendingArticleText;
  int articleImportVisit = 0;
  ({double scroll, bool keyboard, LibraryArticleSource source})? importCaller;
  bool fetchImportImmediately = false;
  String feedReturn = 'settings';
  double feedScroll = 0;
  double? feedSourceListScroll;
  double? reopenDiscoverFilter;
  Json? storageSnapshot;
  bool storageLoadFailed = false;
  Timer? storageRefresh;
  int storageRequest = 0;
  bool resourceTransferOpen = false;
  bool checkedResourceRecovery = false;
  int resourceRecoveryRequest = 0;
  RecoveredResourceImport? recoveredResourceImport;
  String? resourceImportPackId;
  String? resourceImportKind;
  String? resourceImportVariant;
  double resourceTransferScroll = 0;
  bool resourceTransferKeyboard = false;
  final resourceImportFocus = FocusNode();
  final recommendedPackFocus = FocusNode();
  String? resourceRecommendation;
  final storageRoutes =
      <({StorageRoute route, double scroll, bool keyboard})>[];
  final storageOverviewFocus = FocusNode();
  final storageBackFocus = FocusNode();
  final storageOpenerFocus = FocusNode();
  StorageRoute? storageReturnRoute;
  final capture = TextEditingController();
  final scroll = ScrollController();
  final studyGrammarPosition = StudyGrammarPosition();
  final portionScroll = PortionScrollController();
  final portionTarget = TextEditingController();
  PortionPreviewState? portion;
  ({
    PortionPreviewState preview,
    double scroll,
    PortionReadingAnchor? anchor,
    bool keyboard,
  })?
  portionSetup;
  ActiveWork? activeWork;
  late final SemanticsHandle semantics;
  final pendingTyping = <_PracticeEdit>[];
  Timer? practiceTimer;
  ({Json selection, Object id, Future<void> completion})? practiceDrain;
  int libraryNavigation = 0;
  int creditedClock = 0;
  TypingPreviewPlan? typingPreviewPlan;
  final projectedTyping = ValueNotifier<TypingVisualCursor?>(null);
  final typingError = ValueNotifier<_TypingError?>(null);
  late final passageChanges = Listenable.merge([projectedTyping, typingError]);
  Object? inputAwaitingFeedback;
  Timer? typingErrorTimer;
  final passageCaretAnchor = GlobalKey();
  final typingTargetStart = GlobalKey();
  final typingTargetEnd = GlobalKey();
  bool typingRevealPending = false;
  _PracticeRecovery? practiceRecovery;
  bool practiceStarted = false;
  bool practiceFrozen = false;
  Json? practiceLeaving;
  Json? startingPractice;
  web.HTMLAudioElement? audio;
  bool speakingSummary = false;
  _DiscoverPreview? speakingDiscoverPreview;
  late LocalSpeech localSpeech;
  int audioRequest = 0;
  Json? library;
  Json? selection;
  Json? lesson;
  Json? checkpoint;
  Json? studyMetrics;
  List? studyInputKeys;
  Json? studyRomajiRules;
  String? studyPlanId;
  String? studyParseId;
  String? studyStatus;
  bool? studyAudioAvailable;
  Json? studyNativeSpeech;
  Json? studyOverviewSpeech;
  Json? overviewResult;
  int overviewRequest = 0;
  List<Json> senses = [];
  ({_KanjiWordAddress address, Future<Json> response, Json? result})?
  _kanjiLookup;
  List<Json>? corpus;
  String locale = web.window.localStorage.getItem('locale') == 'en'
      ? 'en'
      : 'zh-CN';
  Preferences preferences = Preferences.load();
  Preferences? editPreferences;
  int studyPreferenceVersion = 0;
  bool savingStudyPreferences = false;
  Future<void> pendingStudyControl = Future.value();
  ({Preferences settings, int version})? referenceEditBase;
  SettingsReturn? analysisReturn;
  SettingsReturn? referenceReturn;
  SettingsReturn? settingsResourceReturn;
  late String referenceTarget;
  bool savingCrossArticleReview = false;
  late String settingsTarget = preferences.target;
  String? referenceOverride;
  String origin = 'practice';
  bool overview = false;
  bool overviewNeedsPractice = false;
  bool review = false;
  ReviewState reviewState = ReviewState();
  _PracticeArchive? practiceArchive;
  Json? archivedPractice;
  String? archiveFocusId;
  ({Object? lessonId, Object? revision, bool portion})? libraryReviewFocusId;
  ({String id, Object ticket})? archiveOpening;
  PersonalEntry? personalEntry;
  double personalReturnScroll = 0;
  FocusNode? personalReturnFocus;
  double libraryScroll = 0;
  SettingsReturn? backupReturn;
  final backupEntryFocus = FocusNode();
  final backupBackFocus = FocusNode();
  final watch = Stopwatch()..start();
  final elapsedDisplay = ValueNotifier<int>(0);
  late final Timer clockTimer;
  int clock = 0;
  int lastTick = 0;
  int lastActivity = 0;
  bool foreground = false;
  String page = 'practice';
  ({
    Json request,
    String language,
    FocusNode caller,
    bool keyboard,
    double scroll,
  })?
  mistakeDrill;
  String tab = 'grammar';
  String error = '';
  String analysis = '';
  bool analyzing = false;
  bool focus = false;
  bool peek = false;
  bool translation = true;
  int? wordOverride;
  bool moreDefinitions = false;

  List<Json> get tracks => objects(library!['tracks']);
  List<String> get learningLanguages =>
      tracks.map((track) => track['target'] as String).toSet().toList();
  List<String> supported(String target) => tracks
      .where((item) => item['target'] == target)
      .map((item) => item['reference'] as String)
      .toList();
  List<String> get activeReferences {
    final target = lesson?['target'] as String? ?? preferences.target;
    return articleReferences(target);
  }

  List<String> articleReferences(String target) =>
      preferences.references(target, supported(target));

  String? get reference => activeReferences.contains(referenceOverride)
      ? referenceOverride
      : activeReferences.firstOrNull;
  Json get sources => object(library!['sources']);
  List<Json> get sentences => objects(lesson!['sentences']);
  bool get complete => checkpoint?['complete'] == true;
  bool get usingIme => checkpoint?['inputProfile']?['mode'] == 'japaneseIme';
  bool get nativeAndroid => library?['platform'] == 'android';
  bool get nativeIos => library?['platform'] == 'ios';
  bool get touchTyping =>
      nativeAndroid ||
      nativeIos ||
      web.window.matchMedia('(any-pointer: coarse)').matches;
  bool get studying =>
      page == 'practice' &&
      lesson != null &&
      archivedPractice == null &&
      !overview &&
      personalEntry == null &&
      mistakeDrill == null &&
      !reviewState.overlaysStudy &&
      !complete;
  int get lineIndex => checkpoint!['sentence'] as int;
  int get unitIndex => checkpoint!['unit'] as int;
  int get wordIndex => wordOverride ?? unitIndex;
  Json get sentence => sentences[lineIndex];

  ThemeMode get themeMode => switch (preferences.appearance) {
    'light' => ThemeMode.light,
    'dark' => ThemeMode.dark,
    _ => ThemeMode.system,
  };

  StudyPalette get palette => switch (themeMode) {
    ThemeMode.light => StudyPalette.light,
    ThemeMode.dark => StudyPalette.dark,
    ThemeMode.system => StudyPalette.forBrightness(
      WidgetsBinding.instance.platformDispatcher.platformBrightness,
    ),
  };
  Color get ink => palette.ink;
  Color get dim => palette.quiet;
  Color get accent => palette.accent;
  Color get tint => palette.tint;
  Color get edge => palette.border;
  Color get surface => palette.background;
  Color get paper => palette.paper;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    web.document.addEventListener('visibilitychange', passageVisibilityChanged);
    semantics = WidgetsBinding.instance.ensureSemantics();
    capture.addListener(consumeComposition);
    inputFocus.addListener(syncStudyKeyboardCapture);
    localSpeech = LocalSpeech(() {
      if (mounted && (lesson != null || visibleDiscoverPreview != null)) {
        setState(() {});
      }
    });
    // Route practice keys before the focused widget's shortcuts.
    FocusManager.instance.addEarlyKeyEventHandler(onKey);
    clockTimer = Timer.periodic(const Duration(milliseconds: 250), (_) {
      tickPracticeClock(
        practiceStarted &&
            studying &&
            !practiceFrozen &&
            web.document.hasFocus() &&
            !web.document.hidden,
      );
      if (studying) elapsedDisplay.value = elapsed ~/ 1000;
    });
    load();
    unawaited(refreshRemoteLlmSummary());
  }

  @override
  void didChangePlatformBrightness() {
    if (mounted && themeMode == ThemeMode.system) setState(() {});
  }

  @override
  void didChangeMetrics() {
    if (inputFocus.hasFocus) revealTypingTarget();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    passageAnalysis.sync();
    if (state == AppLifecycleState.resumed) {
      syncStudyKeyboardCapture();
    } else {
      stopDiscoverSpeech();
      updateStudyKeyboardCapture(false);
    }
    if (state == AppLifecycleState.inactive) {
      tickPracticeClock(
        foreground && practiceStarted && studying && !practiceFrozen,
      );
      foreground = false;
      unawaited(flushPractice());
    }
    if (state == AppLifecycleState.hidden ||
        state == AppLifecycleState.paused ||
        state == AppLifecycleState.detached) {
      unawaited(pausePractice());
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    web.document.removeEventListener(
      'visibilitychange',
      passageVisibilityChanged,
    );
    passageAnalysis.cancel();
    preparedTranslation.dispose();
    FocusManager.instance.removeEarlyKeyEventHandler(onKey);
    inputFocus.removeListener(syncStudyKeyboardCapture);
    updateStudyKeyboardCapture(false);
    analysisSettingsFocus.dispose();
    analysisSettingsBackFocus.dispose();
    modelRoutingFocus.dispose();
    apiProfilesFocus.dispose();
    referenceSettingsFocus.dispose();
    referenceSettingsBackFocus.dispose();
    settingsResourcesFocus.dispose();
    settingsResourcesBackFocus.dispose();
    shortcutSettingsFocus.dispose();
    shortcutBackFocus.dispose();
    backupEntryFocus.dispose();
    backupBackFocus.dispose();
    resourceImportFocus.dispose();
    recommendedPackFocus.dispose();
    storageOverviewFocus.dispose();
    storageBackFocus.dispose();
    storageOpenerFocus.dispose();
    dailySettingsFocus.dispose();
    dailySettingsBackFocus.dispose();
    typingStatisticsSettingsFocus.dispose();
    typingStatisticsBackFocus.dispose();
    settingsLanguageFocus.dispose();
    for (final node in shortcutRows.values) {
      node.dispose();
    }
    semantics.dispose();
    clockTimer.cancel();
    practiceTimer?.cancel();
    typingErrorTimer?.cancel();
    storageRefresh?.cancel();
    contextualCards.dispose();
    overviewRequest++;
    elapsedDisplay.dispose();
    projectedTyping.dispose();
    typingError.dispose();
    audio?.pause();
    localSpeech.dispose();
    capture.removeListener(consumeComposition);
    capture.dispose();
    practiceFocus.dispose();
    inputFocus.dispose();
    modeFocus.dispose();
    lookupFocus.dispose();
    closeLookupFocus.dispose();
    sourceSentenceFocus.dispose();
    sourceReturnFocus.dispose();
    sourceOverviewFocus.dispose();
    overviewBackFocus.dispose();
    reviewBackFocus.dispose();
    reviewNextLessonFocus.dispose();
    reviewElementsFocus.dispose();
    libraryMistakesFocus.dispose();
    reviewMistakesFocus.dispose();
    portionMistakesFocus.dispose();
    for (final node in reviewTabFocus.values) {
      node.dispose();
    }
    wordDetailBackFocus.dispose();
    wordDetailOpenerFocus.dispose();
    reviewNoteFocus.dispose();
    wordRelationFocus.dispose();
    reviewWordFilterFocus.dispose();
    archiveRowFocus.dispose();
    libraryReviewRowFocus.dispose();
    portionReviewFocus.dispose();
    portionNextFocus.dispose();
    portionBackFocus.dispose();
    portionBeginFocus.dispose();
    libraryArticleCallerFocus.dispose();
    portionChapterFocus.dispose();
    portionEarlierFocus.dispose();
    portionLaterFocus.dispose();
    portionSetupBackFocus.dispose();
    portionReferencesFocus.dispose();
    portionBilingualFocus.dispose();
    sentenceTabFocus.dispose();
    studyReferenceFocus.dispose();
    scroll.dispose();
    portionScroll.dispose();
    portionTarget.dispose();
    discoverSearch.dispose();
    discoverFilterFocus.dispose();
    discoverSourceChoices.dispose();
    feedSettingsFocus.dispose();
    offlineCopyFocus.dispose();
    super.dispose();
  }

  String t(String key, [Map<String, Object> values = const {}]) {
    final text =
        (widget.catalogs[locale]![key] ?? widget.catalogs['en']![key] ?? key)
            as String;
    return text
        .replaceAllMapped(
          RegExp(r'\{(\w+), plural, one \{([^{}]*)\} other \{([^{}]*)\}\}'),
          (match) {
            final value = values[match.group(1)];
            return value is num
                ? match.group(value == 1 ? 2 : 3)!.replaceAll('#', '$value')
                : match.group(0)!;
          },
        )
        .replaceAllMapped(
          RegExp(r'\{(\w+)(?:, number)?\}'),
          (match) => values[match.group(1)]?.toString() ?? match.group(0)!,
        );
  }

  String language(String tag) =>
      t('language.name.${tag == 'zh-CN' ? 'zh' : tag}');

  DailyTarget savedDailyTarget(String target) => dailyTarget(
    target,
    object(library!['dailyStudy']),
    library?['dailyStudyTargets'],
  );

  String portionRangeLabel(int start, int end) => start + 1 == end
      ? t('portion.sentence_number', {'number': end})
      : t('portion.sentence_range', {'start': start + 1, 'end': end});

  Json planOptions(Json data) => {
    'targetQuantity': data['targetQuantity'],
    'targetUnit': data['targetUnit'],
    'preferOver': data['preferOver'],
  };

  Future<void> migrateDailyTargets(Json result) async {
    final source = preferences;
    final legacy = source.data['dailyTargets'];
    if (legacy is! Map || legacy.isEmpty) return;
    final defaults = object(result['dailyStudy']);
    final languages = objects(result['tracks'])
        .map((track) => track['target'] as String)
        .toSet();
    final targets = {
      for (final language in languages)
        if (validDailyTarget(legacy[language]))
          language: dailyTargetData(dailyTarget(language, defaults, legacy)),
    };
    if (targets.isEmpty) return;
    result['dailyStudyTargets'] = await engine.call(
      'migrateDailyStudyTargets',
      targets,
    );
    if (!mounted ||
        !identical(source, preferences) ||
        !identical(legacy, source.data['dailyTargets']))
      return;
    final remaining = object(legacy)
      ..removeWhere((language, _) => targets.containsKey(language));
    source.data['dailyTargets'] = remaining;
    source.save();
  }

  Future<void> load() async {
    try {
      final result = object(await engine.call('library'));
      if (result['protocolVersion'] != 1) {
        throw StateError('Unsupported engine protocol');
      }
      if (!mounted) return;
      if (result['restoredPreferences'] != null) {
        applyRestoredPreferences(object(result['restoredPreferences']));
      }
      await migrateDailyTargets(result);
      result['studyPreferences'] ??= await engine.call(
        'migrateStudyPreferences',
        preferences.data,
      );
      if (!mounted) return;
      setState(() {
        library = result;
        acceptStudySettings(object(result['studyPreferences']));
        final preview = discoverPreview;
        if (preview != null && preview.kind != _DiscoverKind.feed) {
          final items = objects(
            result[preview.kind == _DiscoverKind.work ? 'works' : 'lessons'] ??
                [],
          );
          if (!items.any(
            (item) =>
                item['historical'] != true &&
                preview.includes(preview.kind, item),
          )) {
            stopDiscoverSpeech();
            discoverPreview = null;
          }
        }
        final targets = learningLanguages;
        if (targets.isNotEmpty && !targets.contains(preferences.target)) {
          preferences.target = targets.first;
        }
        if (!targets.contains(settingsTarget))
          settingsTarget = preferences.target;
      });
      if (!checkedResourceRecovery) {
        checkedResourceRecovery = true;
        unawaited(
          restoreStartupResourceFlow(
            profileRestored: result['restoredPreferences'] != null,
          ),
        );
      }
    } catch (failure) {
      report(failure);
    }
  }

  void acceptStudySettings(Json saved) {
    final version = saved['version'] as int;
    if (version < studyPreferenceVersion) return;
    studyPreferenceVersion = version;
    library?['studyPreferences'] = saved;
    preferences = preferences.withStudySettings(saved);
    preferences.save();
  }

  Future<bool> updateStudySettings(
    String scope,
    Json changes, {
    int? expected,
    void Function(Object failure, String message)? onFailure,
  }) async {
    if (savingStudyPreferences) return false;
    setState(() {
      savingStudyPreferences = true;
      error = '';
    });
    try {
      final saved = object(
        await engine.call('updateStudyPreferences', {
          'scope': scope,
          'expectedVersion': expected ?? studyPreferenceVersion,
          'changes': changes,
        }),
      );
      if (!mounted) return false;
      setState(() => acceptStudySettings(saved));
      return true;
    } catch (failure) {
      if (practiceFailureCode(failure) == 'version_conflict') {
        try {
          final saved = object(
            await engine.call('getStudyPreferences', {
              'language': settingsTarget,
            }),
          );
          if (mounted) setState(() => acceptStudySettings(saved));
        } catch (readFailure) {
          debugPrint('$readFailure');
        }
        (onFailure ?? report)(failure, 'settings.preferences_changed');
      } else {
        (onFailure ?? report)(failure, 'draft.error');
      }
      return false;
    } finally {
      if (mounted) setState(() => savingStudyPreferences = false);
    }
  }

  void report(Object failure, [String message = 'draft.error']) {
    debugPrint(failure.toString());
    if (mounted) setState(() => error = t(message));
  }

  void clearStudy() {
    contextualCards.resetReviewNotes();
    releasePortionTranslation(portion);
    releasePortionProposal(portion);
    overviewRequest++;
    overviewResult = null;
    stopSpeech();
    selection = null;
    lesson = null;
    activeWork = null;
    analysisReturn = null;
    referenceReturn = null;
    editPreferences = null;
    referenceEditBase = null;
    settingsResourceReturn = null;
    dailyReturn = null;
    portionSetup = null;
    portion = null;
    checkpoint = null;
    studyMetrics = null;
    studyInputKeys = null;
    studyRomajiRules = null;
    studyPlanId = null;
    studyParseId = null;
    studyStatus = null;
    resetTypingPreview();
    capture.clear();
    studyAudioAvailable = null;
    studyNativeSpeech = null;
    studyOverviewSpeech = null;
    overview = false;
    overviewNeedsPractice = false;
    review = false;
    reviewState = ReviewState();
    archivedPractice = null;
    archiveFocusId = null;
    libraryReviewFocusId = null;
    libraryArticleCaller = null;
    libraryOverviewSource = null;
    archiveOpening = null;
    personalEntry = null;
    personalReturnFocus = null;
    mistakeDrill = null;
    referenceOverride = null;
    clock = 0;
    creditedClock = 0;
    focus = false;
    peek = false;
    lookupReturnFocus = null;
    analysis = '';
    analyzing = false;
    corpus = null;
    error = '';
    wordOverride = null;
    moreDefinitions = false;
    senses = [];
    _kanjiLookup = null;
    inputFocus.unfocus();
    if (scroll.hasClients) scroll.jumpTo(0);
  }

  Future<void> open(
    Json selected, {
    double? returnScroll,
    LibraryArticleSource? source,
  }) async {
    final destination = page;
    final openedWithKeyboard = keyboardFocus;
    libraryScroll = returnScroll ?? scrollOffset;
    final checkpoint = object(selected['checkpoint']);
    final started = hasStartedPractice(checkpoint);
    final saved = resumablePortionFor(selected);
    if (saved != null && (destination == 'discover' || !started)) {
      await openSavedPortion(saved, selected, returnScroll: libraryScroll);
      return;
    }
    final active = tracks.where((item) => item['target'] == selected['target']);
    final transport =
        active.where((item) => item['reference'] == reference).firstOrNull ??
        active.first;
    final next = <String, dynamic>{
      'trackId': transport['id'],
      'lessonId': selected['id'],
      'revision': selected['revision'],
    };
    setState(() {
      clearStudy();
      origin = destination;
    });
    if ((selected['source'] as String).startsWith('local-') && !started) {
      setState(() => selection = next);
      final address = {
        'trackId': transport['id'],
        'workId': selected['id'],
        'revision': selected['revision'],
      };
      try {
        final preview = await previewWork(address);
        if (!mounted || !identical(selection, next)) return;
        if (preview['resumablePortion'] case final Map saved) {
          await openSavedPortion(
            object(saved),
            selected,
            returnScroll: libraryScroll,
          );
          return;
        }
        if (preview['exceedsTarget'] == true ||
            preview['resume'] == true ||
            (preview['coveredSentences'] as int) > 0) {
          setState(() {
            clearStudy();
            portion = PortionPreviewState(
              address,
              destination,
              libraryScroll,
              returnSource: source,
            )..data = preview;
            portionTarget.text = '${preview['targetQuantity']}';
            page = 'portion';
          });
          setPortionProposal(portion!, preview);
          if (openedWithKeyboard) portionBackFocus.requestFocus();
          return;
        }
      } catch (failure) {
        if (mounted && identical(selection, next)) report(failure);
        return;
      }
    }
    await openSelection(
      next,
      sessionId: checkpoint['sessionId'] as String?,
      preview: destination == 'discover' || !started,
    );
    if (!mounted || !identical(selection, next)) return;
    if (overview) {
      libraryOverviewSource = source;
      if (openedWithKeyboard) overviewBackFocus.requestFocus();
    } else if (complete && openedWithKeyboard) {
      restoreScroll(0, reviewBackFocus);
    }
  }

  Future<Json> previewWork(Json address, [Json options = const {}]) async {
    final track = tracks.firstWhere((item) => item['id'] == address['trackId']);
    final request = {
      ...address,
      'inputProfile': preferences.inputProfile(track['target'] as String),
      ...options,
    };
    if (options['start'] == null &&
        options['end'] == null &&
        options['suggestionId'] == null) {
      return object(
        object(await engine.call('previewStudyPortion', request))['preview'],
      );
    }
    return object(await engine.call('workPreview', request));
  }

  Future<void> openSelection(
    Json next, {
    String? sessionId,
    String? articleId,
    bool preview = false,
    Json? prepared,
  }) async {
    setState(() {
      selection = next;
      resetTypingPreview();
    });
    try {
      final target =
          tracks.firstWhere((track) => track['id'] == next['trackId'])['target']
              as String;
      bool current() => mounted && identical(selection, next);
      final canPreview = library?['canPreviewArticleOverview'] == true;
      final previewing = preview && canPreview;
      final result =
          prepared ??
          (previewing
              ? object(await engine.call('previewArticleOverview', next))
              : await engine.openPracticeSelection(
                  next,
                  preferences.inputProfile(target),
                  managed: library?['canManagePracticeSessions'] == true,
                  current: current,
                  sessionId: sessionId,
                  articleId: articleId,
                ));
      if (!current() || result == null) return;
      final saved = object(result['checkpoint']);
      final showOverview =
          previewing ||
          !canPreview &&
              activeWork == null &&
              (origin == 'discover' || !hasStartedPractice(saved));
      final activation = showOverview
          ? null
          : await resumePausedStudy(
              next,
              saved,
              result['planId'] as String?,
              result['session']?['status'] as String?,
              current,
            );
      if (!current()) return;
      setState(() {
        loadPracticeStudy(result);
        applyPracticeActivation(activation);
        overview = showOverview;
        overviewNeedsPractice = previewing;
        if (!overview) page = 'practice';
        practiceStarted = !overview && !complete;
        startPracticeClock();
        if (preferences.enabled('summary') && library!['canAnalyze'] == true) {
          overviewResult = {'state': 'pending', 'summary': null};
        }
      });
      if (overviewResult != null) {
        unawaited(refreshOverview(next, activeReferences));
      }
      if (overview) {
        restoreScroll();
      } else {
        focusPractice();
        revealTypingTarget();
        await lookup();
      }
    } catch (failure) {
      if (mounted && identical(selection, next)) report(failure);
    }
  }

  void focusPractice() {
    final selected = selection;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && studying && identical(selection, selected)) {
        (usingIme ? inputFocus : practiceFocus).requestFocus();
      }
    });
  }

  static const studyTypingFieldId = 'study-typing-field';

  void focusStudyInput() {
    if (nativeIos) allowIosStudyKeyboard();
    final editor = inputFocus.context
        ?.findAncestorStateOfType<EditableTextState>();
    if (editor != null) {
      editor.requestKeyboard();
    } else {
      inputFocus.requestFocus();
    }
    revealTypingTarget();
    if (nativeIos) {
      // Focus the semantic editor while the tap still has user activation.
      focusIosStudyEditor();
      // A Study layout change can recreate the editor during the current frame.
      unawaited(
        WidgetsBinding.instance.endOfFrame.then((_) {
          if (mounted && studying && inputFocus.hasFocus) focusIosStudyEditor();
        }),
      );
    }
  }

  void focusIosStudyEditor() {
    final field = web.document.querySelector(
      '[flt-semantics-identifier="$studyTypingFieldId"] input',
    ) as web.HTMLElement?;
    if (field != null &&
        web.document.hasFocus() &&
        web.document.activeElement != field) {
      field.focus(web.FocusOptions(preventScroll: true));
    }
  }

  void syncStudyKeyboardCapture() {
    updateStudyKeyboardCapture(
      studying &&
          preferences.enabled('hideSoftKeyboard') &&
          inputFocus.hasFocus &&
          web.document.hasFocus() &&
          !web.document.hidden,
    );
  }

  void updateStudyKeyboardCapture(bool enabled) {
    if (nativeAndroid) {
      setStudyKeyboardCapture(enabled);
    } else if (nativeIos) {
      setIosStudyKeyboardCapture(enabled);
    }
  }

  void consumeComposition() {
    if (!studying || !usingIme) return;
    final pending = capture.value;
    if (pending.text.isEmpty || !pending.composing.isCollapsed) return;
    final selected = selection;
    scheduleMicrotask(() {
      if (!mounted ||
          !identical(selection, selected) ||
          capture.value != pending)
        return;
      capture.clear();
      for (final grapheme in pending.text.characters) {
        if (!RegExp(r'[\x00-\x1f\x7f-\x9f]').hasMatch(grapheme))
          mutate(grapheme);
      }
    });
  }

  List<String> inputKeys(Json unit, int line, int position) =>
      ((studyInputKeys?[line] as List?)?[position] as List? ??
              unit['keys'] as List)
          .cast<String>();

  String? inputHint(Json unit, List<String> keys, String typed) {
    if (typed.isNotEmpty && studyRomajiRules != null && lesson != null) {
      final plan = typingPreviewPlan ??= TypingPreviewPlan(
        lesson!,
        studyInputKeys,
        studyRomajiRules,
      );
      final dynamic = plan.hint(unit, keys, typed);
      if (dynamic != null) return dynamic;
    }
    return keys.where((key) => key.startsWith(typed)).firstOrNull ??
        keys.firstOrNull;
  }

  Future<void> refreshPortion(
    Json options, {
    bool manual = false,
    bool windowOnly = false,
  }) async {
    final current = portion;
    if (current == null || current.loading) return;
    final previous = current.data;
    current.windowRequest = null;
    final replan =
        !options.containsKey('start') &&
        !options.containsKey('end') &&
        !options.containsKey('windowStart');
    setState(() {
      current.loading = true;
      error = '';
    });
    try {
      Future<Json> read() => previewWork(current.address, {
        'nextUnread': current.nextUnread,
        ...options,
      });
      final proposalId = current.data?['draftId'];
      Json result;
      var refreshed = false;
      if (manual && proposalId is String) {
        try {
          final revision = object(
            await engine.call('reviseStudyPortion', {
              'proposalId': proposalId,
              'start': options['start'],
              'end': options['end'],
              'windowStart': options['windowStart'],
            }),
          );
          result = object(revision['preview']);
        } catch (failure) {
          if (practiceFailureCode(failure) != 'version_conflict') rethrow;
          if (!mounted || !identical(portion, current)) return;
          releasePortionProposal(current);
          result = await read();
          refreshed = true;
        }
      } else {
        result = await read();
      }
      if (!mounted || !identical(portion, current)) return;
      if (windowOnly && previous != null) {
        final lines = objects(result['sentences']);
        if (result['parseId'] == previous['parseId'] &&
            lines.firstOrNull?['index'] == options['windowStart']) {
          setState(() => applyPortionWindow(current, previous, result, lines));
        }
        return;
      }
      if (result['resumablePortion'] case final Map saved
          when current.resumeExisting && current.data == null) {
        await openSavedPortion(
          object(saved),
          object(result['work']),
          returnScroll: current.returnScroll,
        );
        return;
      }
      final target = '${result['targetQuantity']}';
      if (portionTarget.text != target) portionTarget.text = target;
      if (current.data?['parseId'] != result['parseId']) {
        releasePortionTranslation(current);
        current.versions.clear();
      }
      setState(() {
        current.data = result;
        if (refreshed) current.progressRefreshed = true;
      });
      if (replan) setPortionProposal(current, result);
    } catch (failure) {
      if (options.containsKey('suggestionId') &&
          practiceFailureCode(failure) == 'version_conflict') {
        rethrow;
      }
      if (mounted && identical(portion, current)) report(failure);
    } finally {
      if (mounted && identical(portion, current)) {
        setState(() => current.loading = false);
        if (current.bilingual != null)
          schedulePortionTranslation(
            current,
            const Duration(milliseconds: 100),
          );
      }
    }
  }

  Future<void> scrollPortionWindow(
    PortionPreviewState preview,
    int window,
    bool Function(int first, int after) showsAnchor,
  ) async {
    final data = preview.data;
    if (!identical(portion, preview) ||
        data == null ||
        preview.loading ||
        preview.windowRequest != null)
      return;
    final ticket = Object();
    preview.windowRequest = ticket;
    bool current() =>
        mounted &&
        page == 'portion' &&
        identical(portion, preview) &&
        identical(preview.windowRequest, ticket) &&
        identical(preview.data, data);
    try {
      final range = object(data['range']);
      final result = await previewWork(preview.address, {
        'nextUnread': preview.nextUnread,
        if (range['start'] != range['end']) ...range,
        'windowStart': window,
        ...planOptions(data),
      });
      if (!current() || result['parseId'] != data['parseId']) return;
      final lines = objects(result['sentences']);
      if (lines.isEmpty || lines.first['index'] != window) return;
      final after = (lines.last['index'] as int) + 1;
      if (!showsAnchor(window, after)) return;
      setState(() {
        applyPortionWindow(preview, data, result, lines);
        preview.windowShift++;
      });
    } catch (failure) {
      if (current()) debugPrint('$failure');
    } finally {
      if (identical(preview.windowRequest, ticket))
        preview.windowRequest = null;
    }
  }

  void applyPortionWindow(
    PortionPreviewState preview,
    Json previous,
    Json result,
    List<Json> lines,
  ) {
    final first = lines.first['index'] as int;
    final last = lines.last['index'] as int;
    preview.translationRequest++;
    preview.translationTimer?.cancel();
    preview.visible = const [];
    for (final versions in preview.versions.values) {
      versions.removeWhere((index, _) => index < first || index > last);
    }
    preview.data = {
      ...previous,
      'sentences': lines,
      'coveredSentences': result['coveredSentences'],
      'typedSentences': result['typedSentences'],
      'unknownCoveredSentences': result['unknownCoveredSentences'],
    };
  }

  Future<void> openWork(Json work, LibraryArticleSource source) async {
    final destination = page;
    final keyboard = keyboardFocus;
    libraryScroll = scrollOffset;
    final saved = resumablePortionFor(work);
    if (saved != null) {
      await openSavedPortion(saved, work, returnScroll: libraryScroll);
      return;
    }
    final available = tracks.where((item) => item['target'] == work['target']);
    final track =
        available.where((item) => item['reference'] == reference).firstOrNull ??
        available.first;
    setState(() {
      clearStudy();
      page = 'portion';
      portion = PortionPreviewState(
        {
          'trackId': track['id'],
          'workId': work['id'],
          'revision': work['revision'],
        },
        destination,
        libraryScroll,
        resumeExisting: true,
        returnSource: source,
      );
    });
    if (keyboard) portionBackFocus.requestFocus();
    unawaited(refreshPortion(const {}));
  }

  void nextPortion() {
    final current = activeWork;
    if (current == null) return;
    final keyboard = keyboardFocus;
    stopSpeech();
    setState(() {
      page = 'portion';
      portion = PortionPreviewState(
        current.address,
        'practice',
        scrollOffset,
        nextUnread: true,
      );
    });
    if (scroll.hasClients) scroll.jumpTo(0);
    if (keyboard) portionBackFocus.requestFocus();
    unawaited(refreshPortion(const {}));
  }

  void closePortion() {
    releasePortionTranslation(portion);
    releasePortionProposal(portion);
    final from = portion?.from ?? 'practice';
    final offset = portion?.returnScroll ?? 0.0;
    final source = portion?.returnSource;
    final focus = !keyboardFocus
        ? null
        : portion?.nextUnread == true
        ? portionNextFocus
        : source != null
        ? libraryArticleCallerFocus
        : null;
    setState(() {
      page = from;
      portion = null;
      libraryArticleCaller = source;
      error = '';
    });
    restoreScroll(offset, focus);
    if (from == 'discover' && discoveryLanguage != preferences.target) {
      unawaited(loadDiscovery());
    }
  }

  LibraryArticleSource libraryArticleSource(
    _DiscoverKind kind,
    Json item, {
    bool inPreview = false,
    _LibraryArticleAction action = _LibraryArticleAction.open,
  }) => (
    page: page,
    action: action,
    kind: kind,
    id: kind == _DiscoverKind.feed
        ? (item['sourceId'], item['itemId'])
        : item['id'],
    revision: item['revision'],
    inPreview: inPreview,
  );

  FocusNode? libraryArticleFocusFor(
    LibraryArticleSource source, {
    bool alternate = false,
  }) {
    final caller = libraryArticleCaller;
    if (caller == source ||
        alternate &&
            caller ==
                (
                  page: source.page,
                  action: source.action,
                  kind: source.kind,
                  id: source.id,
                  revision: source.revision,
                  inPreview: !source.inPreview,
                )) {
      return libraryArticleCallerFocus;
    }
    return null;
  }

  LibraryArticleSource discoverImportSource(_LibraryArticleAction action) => (
    page: 'discover',
    action: action,
    kind: null,
    id: null,
    revision: null,
    inPreview: false,
  );

  void openPortionSetup(
    PortionPreviewState preview, {
    required bool resources,
  }) {
    if (preview.loading || preview.data == null) return;
    final keyboard = keyboardFocus;
    portionSetup = (
      preview: preview,
      scroll: scrollOffset,
      anchor: portionScroll.readingAnchor,
      keyboard: keyboard,
    );
    releasePortionTranslation(preview);
    preview.visible = const [];
    if (resources) {
      setState(() => page = 'resources');
      unawaited(loadStorage());
    } else {
      openReferenceSettings(
        learningLanguage: object(preview.data!['work'])['target'] as String,
      );
    }
    restoreScroll(0, keyboard ? portionSetupBackFocus : null);
  }

  void returnFromPortionSetup() {
    final saved = portionSetup;
    if (saved == null || !identical(portion, saved.preview)) return;
    final preview = saved.preview;
    final target = object(preview.data!['work'])['target'] as String;
    final focusNode = preferences.references(target, supported(target)).isEmpty
        ? portionReferencesFocus
        : portionBilingualFocus;
    setState(() {
      if (page == 'resources') {
        for (final values in preview.versions.values) {
          values.removeWhere((_, value) => value['state'] == 'unavailable');
        }
      }
      preview.initialAnchor = saved.anchor;
      portionSetup = null;
      page = 'portion';
    });
    restoreScroll(saved.scroll, saved.keyboard ? focusNode : null);
  }

  void releasePortionProposal(PortionPreviewState? current) {
    final proposal = current?.proposal;
    if (proposal == null || current == null) return;
    current.proposal = null;
    proposal.timer?.cancel();
    unawaited(
      engine
          .call('releaseStudyBoundaryRecommendation', {
            'proposalId': proposal.id,
          })
          .then<void>(
            (_) {},
            onError: (Object failure) => debugPrint('$failure'),
          ),
    );
  }

  void markPortionEdited() {
    final proposal = portion?.proposal;
    if (proposal != null) proposal.edited = true;
  }

  void setPortionProposal(PortionPreviewState current, Json data) {
    final id = data['proposalId'] as String?;
    final existing = current.proposal;
    if (existing != null && existing.id == id) {
      existing.edited = false;
      applySuggestedBoundary(current, existing);
      return;
    }
    releasePortionProposal(current);
    if (id == null || library?['canAnalyze'] != true) return;
    final proposal = PortionProposal(id, object(data['range']));
    current.proposal = proposal;
    final request = <String, dynamic>{
      ...current.address,
      ...planOptions(data),
      'nextUnread': current.nextUnread,
      'proposalId': id,
      'inputProfile': preferences.inputProfile(
        object(data['work'])['target'] as String,
      ),
    };
    bool bound() =>
        mounted &&
        page == 'portion' &&
        identical(portion, current) &&
        identical(current.proposal, proposal);
    Future<void> poll() async {
      if (!bound()) return;
      try {
        final answer = object(
          await engine.call('requestStudyBoundaryRecommendation', request),
        );
        if (!bound()) return;
        if (answer['state'] == 'pending')
          proposal.timer = Timer(const Duration(milliseconds: 280), poll);
        if (answer['state'] == 'ready') {
          proposal.range = object(answer['range']);
          applySuggestedBoundary(current, proposal);
        }
      } catch (failure) {
        debugPrint('$failure');
      }
    }

    unawaited(poll());
  }

  void applySuggestedBoundary(
    PortionPreviewState current,
    PortionProposal proposal,
  ) {
    final data = current.data;
    final range = proposal.range;
    if (!mounted ||
        page != 'portion' ||
        !identical(portion, current) ||
        !identical(current.proposal, proposal) ||
        proposal.edited ||
        data == null ||
        range == null)
      return;
    final selection = object(data['range']);
    if (selection['start'] == range['start'] &&
        selection['end'] == range['end'])
      return;
    if (current.loading || current.choosingReference) {
      proposal.timer = Timer(
        const Duration(milliseconds: 100),
        () => applySuggestedBoundary(current, proposal),
      );
      return;
    }
    unawaited(
      previewSuggestedBoundary(
        current,
        proposal,
      ).catchError((Object failure) => debugPrint('$failure')),
    );
  }

  Future<void> restoreSuggestedBoundary() async {
    final current = portion;
    final data = current?.data;
    if (current == null || data == null) return;
    final proposal = current.proposal;
    if (proposal == null) {
      await refreshPortion(planOptions(data));
      return;
    }
    proposal.edited = true;
    try {
      await refreshPortion({
        ...planOptions(data),
        ...(proposal.range ?? proposal.deterministic),
        'suggestionId': proposal.id,
      });
    } catch (failure) {
      if (!mounted ||
          page != 'portion' ||
          !identical(portion, current) ||
          !identical(current.proposal, proposal))
        return;
      if (practiceFailureCode(failure) == 'version_conflict') {
        releasePortionProposal(current);
        await refreshPortion(planOptions(data));
      } else {
        report(failure);
      }
    }
  }

  Future<void> previewSuggestedBoundary(
    PortionPreviewState current,
    PortionProposal proposal,
  ) async {
    final data = current.data;
    final range = proposal.range;
    if (data == null || range == null) return;
    bool eligible() =>
        mounted &&
        page == 'portion' &&
        identical(portion, current) &&
        identical(current.proposal, proposal) &&
        identical(current.data, data) &&
        !proposal.edited &&
        !current.loading &&
        !current.choosingReference;
    final options = {
      'nextUnread': current.nextUnread,
      ...planOptions(data),
      'windowStart': objects(data['sentences']).firstOrNull?['index'],
    };
    Json? result;
    var refreshed = false;
    try {
      result = await previewWork(current.address, {
        ...options,
        ...range,
        'suggestionId': proposal.id,
      });
    } catch (failure) {
      if (practiceFailureCode(failure) != 'version_conflict') rethrow;
      if (eligible()) {
        result = await previewWork(current.address, {
          ...options,
          ...object(data['range']),
        });
        refreshed = true;
      }
    }
    if (result == null || !eligible()) {
      applySuggestedBoundary(current, proposal);
      return;
    }
    if (refreshed) releasePortionProposal(current);
    if (data['parseId'] != result['parseId']) {
      releasePortionTranslation(current);
      current.versions.clear();
    }
    setState(() {
      current.data = result;
      if (refreshed) current.progressRefreshed = true;
    });
    if (current.bilingual != null)
      schedulePortionTranslation(current, const Duration(milliseconds: 100));
  }

  void releasePortionTranslation(PortionPreviewState? preview) {
    if (preview == null) return;
    preview.translationRequest++;
    preview.translationTimer?.cancel();
    final viewId = preview.translationViewId;
    if (viewId == null) return;
    final pending = preview.translationCall;
    preview.translationViewId = null;
    preview.translationCall = null;
    Future<void> release() async {
      await engine.call('releasePortionPreviewTranslations', {
        'viewId': viewId,
      });
    }

    final closed = pending == null
        ? release()
        : pending.then<void>(
            (_) => release(),
            onError: (Object _) => release(),
          );
    unawaited(closed.catchError((Object failure) => debugPrint('$failure')));
  }

  void setPortionReference(PortionPreviewState preview, String? language) {
    if (preview.bilingual == language) return;
    releasePortionTranslation(preview);
    setState(() {
      preview.bilingual = language;
      preview.visible = const [];
    });
  }

  Future<void> choosePortionReference(
    BuildContext context,
    PortionPreviewState preview,
    List<String> languages,
  ) async {
    preview.choosingReference = true;
    final next = await showDialog<String>(
      context: context,
      builder: (dialog) => SimpleDialog(
        title: Text(t('portion.choose_translation_language')),
        children: [
          for (final tag in languages)
            ListTile(
              title: Text(language(tag)),
              selected: tag == preview.bilingual,
              onTap: () => Navigator.of(dialog).pop(tag),
            ),
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(),
            child: Text(t('common.cancel')),
          ),
        ],
      ),
    );
    preview.choosingReference = false;
    if (mounted && identical(portion, preview) && languages.contains(next))
      setPortionReference(preview, next);
  }

  void reportPortionViewport(PortionPreviewState preview, List<int> indexes) {
    if (preview.bilingual == null || !identical(portion, preview)) return;
    final previous = preview.visible;
    if (previous.length == indexes.length &&
        previous.indexed.every((entry) => entry.$2 == indexes[entry.$1]))
      return;
    preview.visible = indexes;
    schedulePortionTranslation(preview, const Duration(milliseconds: 100));
  }

  void schedulePortionTranslation(PortionPreviewState preview, Duration delay) {
    preview.translationTimer?.cancel();
    final request = ++preview.translationRequest;
    preview.translationTimer = Timer(
      delay,
      () => requestPortionTranslations(preview, request),
    );
  }

  Future<void> requestPortionTranslations(
    PortionPreviewState preview,
    int request,
  ) async {
    final reference = preview.bilingual;
    final data = preview.data;
    bool active() =>
        mounted &&
        page == 'portion' &&
        identical(portion, preview) &&
        identical(preview.data, data) &&
        preview.translationRequest == request &&
        reference == preview.bilingual;
    if (!active() || reference == null || data == null) return;
    if (preview.loading || preview.translationCall != null) {
      schedulePortionTranslation(preview, const Duration(milliseconds: 100));
      return;
    }
    final range = object(data['range']);
    final start = range['start'] as int;
    final end = range['end'] as int;
    final versions = preview.versions[reference] ?? const <int, Json>{};
    final visible = [
      ...preview.visible.where((index) => index >= start && index < end),
      ...preview.visible.where((index) => index < start || index >= end),
    ];
    final indexes = visible
        .where(
          (index) =>
              versions[index] == null || versions[index]?['state'] == 'pending',
        )
        .take(8)
        .toList();
    if (indexes.isEmpty) {
      releasePortionTranslation(preview);
      return;
    }
    final viewId = preview.translationViewId ??= newMutationId();
    final parseId = data['parseId'];
    final pending = engine.call('requestPortionPreviewTranslations', {
      ...preview.address,
      'viewId': viewId,
      'parseId': parseId,
      'reference': reference,
      'visible': [
        for (final index in indexes)
          {'index': index, 'selected': index >= start && index < end},
      ],
    });
    preview.translationCall = pending;
    List<Json> results;
    try {
      final answer = object(await pending);
      if (answer['viewId'] != viewId ||
          answer['articleId'] != preview.address['workId'] ||
          answer['revision'] != preview.address['revision'] ||
          answer['parseId'] != parseId ||
          answer['reference'] != reference)
        return;
      results = objects(answer['translations']);
    } catch (failure) {
      debugPrint('$failure');
      results = [
        for (final index in indexes) {'index': index, 'state': 'unavailable'},
      ];
    } finally {
      if (identical(preview.translationCall, pending))
        preview.translationCall = null;
    }
    if (!active() || preview.translationViewId != viewId) return;
    final merged = {
      ...versions,
      for (final item in results) item['index'] as int: item,
    };
    if (results.any(
      (item) => versions[item['index']]?['state'] != item['state'],
    )) {
      setState(() => preview.versions[reference] = merged);
    }
    final pendingRow = results
        .where((item) => item['state'] == 'pending')
        .firstOrNull;
    if (pendingRow != null) {
      await engine.waitForSentenceResult(pendingRow['cursor']);
      if (active()) schedulePortionTranslation(preview, Duration.zero);
    } else if (visible.any((index) => !merged.containsKey(index))) {
      schedulePortionTranslation(preview, const Duration(milliseconds: 100));
    }
  }

  Future<void> beginPortion() async {
    final current = portion;
    final data = current?.data;
    if (current == null || data == null || current.loading) return;
    final range = object(data['range']);
    if (range['start'] == range['end']) return;
    bool editing() =>
        mounted && page == 'portion' && identical(portion, current);
    final keyboard = keyboardFocus;
    var refreshed = false;
    current.windowRequest = null;
    setState(() {
      current.loading = true;
      error = '';
    });
    try {
      final next = object(
        await engine.call('beginWorkPortion', {
          ...current.address,
          ...range,
          if (data['rangeToken'] case final String token) 'rangeToken': token,
          if (data['draftId'] case final String id) 'proposalId': id,
        }),
      );
      if (!editing()) return;
      final profile = preferences.inputProfile(
        data['work']['target'] as String,
      );
      final managed = library?['canManagePracticeSessions'] == true;
      var study = await engine.openPracticeSelection(
        next,
        profile,
        managed: managed,
        current: editing,
        articleId: current.address['workId'] as String,
      );
      if (!editing() || study == null) return;
      final saved = object(study['checkpoint']);
      final sessionId = saved['sessionId'];
      final repeat =
          managed &&
          sessionId is String &&
          saved['complete'] == true &&
          ((saved['accepted'] as int) > 0 ||
              (saved['skipped'] as List?)?.isNotEmpty == true);
      if (repeat) {
        study = await engine.beginPractice(
          next,
          profile,
          editing,
          parseId: study['session']?['parseId'] as String?,
          replace: {
            'sessionId': sessionId,
            'expectedVersion': saved['sequence'],
          },
        );
        if (!editing()) return;
        if (study['session']?['current'] == false) {
          throw StateError('Unavailable active practice session');
        }
      }
      final chapter =
          objects(data['chapters'] ?? const [])
                  .where(
                    (entry) =>
                        (entry['start'] as int) <= (range['start'] as int),
                  )
                  .lastOrNull?['title']
              as String?;
      setState(() {
        clearStudy();
        if (repeat) invalidatePracticeArchive(keepExpanded: true);
        origin = 'practice';
        page = 'practice';
        activeWork = (
          address: current.address,
          characters: data['characters'] as int,
          chapter: chapter,
        );
      });
      await openSelection(next, prepared: study);
    } catch (failure) {
      if (!editing()) return;
      if (practiceFailureCode(failure) != 'version_conflict') {
        report(failure);
        return;
      }
      releasePortionProposal(current);
      current.loading = false;
      await refreshPortion({
        ...planOptions(data),
        ...range,
        'windowStart': objects(data['sentences']).first['index'],
      });
      refreshed = editing() && !identical(current.data, data);
    } finally {
      if (editing()) {
        setState(() {
          current.loading = false;
          if (refreshed) current.progressRefreshed = true;
        });
        if (refreshed && keyboard) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (editing()) portionBeginFocus.requestFocus();
          });
        }
      }
    }
  }

  void selectPortionSentence(int index) {
    final current = portion;
    final data = current?.data;
    if (current == null || current.loading || data == null) return;
    final lines = objects(data['sentences']);
    if (lines.isEmpty ||
        index < (lines.first['index'] as int) ||
        index > (lines.last['index'] as int))
      return;
    markPortionEdited();
    unawaited(
      refreshPortion({
        'start': index,
        'end': index + 1,
        'windowStart': lines.first['index'],
        ...planOptions(data),
      }, manual: true),
    );
  }

  void adjustPortion(String edge, int step) {
    markPortionEdited();
    final data = portion?.data;
    if (data == null) return;
    final range = object(data['range']);
    range[edge] = (range[edge] as int) + step;
    final start = range['start'] as int;
    final end = range['end'] as int;
    final work = object(data['work']);
    if (start < 0 || start >= end || end > (work['sentenceCount'] as int)) {
      return;
    }
    final index = edge == 'start' ? start : end - 1;
    final lines = objects(data['sentences']);
    final window = lines.any((line) => line['index'] == index)
        ? lines.first['index']
        : (index - 5).clamp(0, index);
    unawaited(
      refreshPortion({
        ...range,
        'windowStart': window,
        ...planOptions(data),
      }, manual: true),
    );
  }

  Future<bool> dragPortion(PortionRange range, int window) async {
    final current = portion;
    final data = current?.data;
    if (data == null) return false;
    await refreshPortion({
      'start': range.start,
      'end': range.end,
      'windowStart': window,
      ...planOptions(data),
    }, manual: true);
    if (!identical(current, portion) || current!.data == null) return false;
    final updated = current.data!;
    final confirmed = object(updated['range']);
    return confirmed['start'] == range.start &&
        confirmed['end'] == range.end &&
        objects(updated['sentences']).firstOrNull?['index'] == window;
  }

  Future<void> changePortionWindow(int window, FocusNode source) async {
    final current = portion;
    final data = current?.data;
    if (current == null || data == null || current.loading) return;
    final keyboard = keyboardFocus;
    final range = object(data['range']);
    await refreshPortion({
      if (range['start'] != range['end']) ...range,
      'windowStart': window,
      ...planOptions(data),
    }, windowOnly: true);
    if (!mounted || page != 'portion' || !identical(portion, current)) return;
    if (!identical(current.data, data) && portionScroll.hasClients) {
      portionScroll.jumpTo(0);
    }
    if (!keyboard) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || page != 'portion' || !identical(portion, current)) return;
      final other = source == portionLaterFocus
          ? portionEarlierFocus
          : portionLaterFocus;
      (source.canRequestFocus ? source : other).requestFocus();
    });
  }

  void showOverviewResult(Json result) {
    if (jsonEncode(overviewResult) == jsonEncode(result)) return;
    if (personalEntry == null &&
        speakingSummary &&
        summaryText(overviewResult) != summaryText(result)) {
      stopSpeech();
    }
    setState(() => overviewResult = result);
  }

  Future<void> refreshOverview(
    Json selected,
    List<String> requested, {
    bool retry = false,
    SummaryTranslationRetry? retryTranslation,
  }) {
    final request = ++overviewRequest;
    return observeArticleOverview(
      engine,
      selected,
      requested,
      isCurrent: () =>
          mounted &&
          identical(selection, selected) &&
          overviewRequest == request,
      currentResult: () => overviewResult,
      onResult: showOverviewResult,
      retry: retry,
      retryTranslation: retryTranslation,
    );
  }

  void retryOverview() {
    final selected = selection;
    if (selected == null || overviewResult?['state'] != 'failed') return;
    showOverviewResult({...overviewResult!, 'state': 'pending'});
    unawaited(refreshOverview(selected, activeReferences, retry: true));
  }

  void retryOverviewTranslation(String reference, String digest) {
    final selected = selection;
    final result = overviewResult;
    final requested = activeReferences;
    if (selected == null ||
        result == null ||
        result['summary']?['digest'] != digest ||
        !requested.contains(reference)) {
      return;
    }
    final states = object(result['translationStates'] ?? const {});
    if (states[reference] != 'failed' && states[reference] != 'unavailable') {
      return;
    }
    showOverviewResult({
      ...result,
      'state': 'pending',
      'translationStates': {...states, reference: 'pending'},
    });
    unawaited(
      refreshOverview(
        selected,
        requested,
        retry: true,
        retryTranslation: (reference: reference, digest: digest),
      ),
    );
  }

  Json? address({bool word = false}) {
    if (selection == null || lesson == null || complete) return null;
    final transport = tracks
        .where(
          (item) =>
              item['target'] == lesson!['target'] &&
              item['reference'] == reference,
        )
        .firstOrNull;
    return {
      'selection': transport == null
          ? selection
          : {...selection!, 'trackId': transport['id']},
      'sentence': lineIndex,
      if (word) 'unit': wordIndex,
    };
  }

  bool sameAddress(Json previous, Json? current) =>
      current != null &&
      object(previous['selection'])['lessonId'] ==
          object(current['selection'])['lessonId'] &&
      object(previous['selection'])['trackId'] ==
          object(current['selection'])['trackId'] &&
      object(previous['selection'])['revision'] ==
          object(current['selection'])['revision'] &&
      previous['sentence'] == current['sentence'] &&
      previous['unit'] == current['unit'];

  Future<void> lookup() async {
    final requested = address(word: true);
    if (requested == null || reference == null) return;
    try {
      final result = objects(await engine.call('lookup', requested));
      if (mounted && sameAddress(requested, address(word: true))) {
        setState(() => senses = result);
      }
    } catch (failure) {
      if (mounted && sameAddress(requested, address(word: true))) {
        report(failure);
      }
    }
  }

  Future<Json> _lookupKanji(_KanjiWordAddress address) {
    final cached = _kanjiLookup;
    if (cached != null && cached.address == address) {
      return cached.response;
    }
    late final Future<Json> response;
    response = engine
        .lookupKanji(address.selection, address.sentence, address.unit)
        .then((result) {
          if (identical(_kanjiLookup?.response, response)) {
            _kanjiLookup = (
              address: address,
              response: response,
              result: result,
            );
          }
          return result;
        })
        .catchError((Object failure) {
          debugPrint('Kanji reference lookup failed: $failure');
          if (identical(_kanjiLookup?.response, response)) _kanjiLookup = null;
          return const <String, dynamic>{'entries': []};
        });
    _kanjiLookup = (address: address, response: response, result: null);
    return response;
  }

  bool get reviewingPassage =>
      archivedPractice != null ||
      (complete && (activeWork == null || reviewState.portion));

  Json? passageAnalysisRequest() {
    final selected = selection;
    final lifecycle = WidgetsBinding.instance.lifecycleState;
    if (!mounted ||
        library?['canPreparePassageAnalysis'] != true ||
        selected == null ||
        lesson == null ||
        page != 'practice' ||
        overview ||
        focus ||
        personalEntry != null ||
        mistakeDrill != null ||
        reviewState.nextLesson != null ||
        reviewState.occurrence != null ||
        web.document.hidden ||
        lifecycle == AppLifecycleState.hidden ||
        lifecycle == AppLifecycleState.paused ||
        lifecycle == AppLifecycleState.detached ||
        (!reviewingPassage &&
            !(studying && practiceStarted && practiceLeaving == null))) {
      return null;
    }
    final references = activeReferences;
    if (references.isEmpty) return null;
    return {'selection': selected, 'references': references};
  }

  void refreshPreparedPassage(int from, int? next) {
    final selected = selection!;
    final references = activeReferences;
    final unitsPerSentence = references.length * 2;
    final until =
        next ?? (lesson!['sentences'] as List).length * unitsPerSentence;
    contextualCards.refreshPrepared(selected, references, from, until);
    final translationReference = reference;
    if (!studying || !translation || translationReference == null) return;
    final index = references.indexOf(translationReference);
    if (index < 0) return;
    final position = lineIndex * unitsPerSentence + index * 2;
    if (position >= from && position < until) {
      preparedTranslation.value++;
    }
  }

  Json? contextualRequest({ReviewAnchor? reviewAnchor}) {
    final selected = selection;
    if (library?['canAnalyze'] != true ||
        selected == null ||
        page != 'practice' ||
        overview ||
        lesson == null ||
        personalEntry != null ||
        mistakeDrill != null ||
        reviewState.nextLesson != null ||
        reviewState.occurrence != null)
      return null;
    final language = reference;
    if (language == null) return null;
    final detail = reviewState.detail;
    int index;
    var schedule = false;
    if (detail != null) {
      index = reviewWordAnchor(detail).sentence;
    } else if (reviewingPassage) {
      if (reviewAnchor == null) return null;
      index = reviewAnchor.sentence;
    } else {
      if (!studying ||
          (focus
              ? !peek
              : !preferences.enabled('showStudyWords') &&
                    !preferences.enabled('showStudyGrammar')))
        return null;
      index = lineIndex;
      schedule = true;
    }
    return {
      'selection': selected,
      'reference': language,
      'sentence': index,
      'schedule': schedule,
    };
  }

  String? grammarContext(Json? current, int sentence, int point) {
    if (current == null || current['index'] != sentence) return null;
    return objects(current['grammar'])
            .where((item) => item['point'] == point)
            .firstOrNull?['note']
        as String?;
  }

  ({Json sense, String? note})? contextualWord(int sentence, int unit) {
    final current = contextualCards.resultFor(contextualRequest());
    if (current == null || current['index'] != sentence) return null;
    final card = objects(current['words'])
        .where((item) => item['unit'] == unit)
        .firstOrNull;
    if (card?['selected'] == null) return null;
    final choice = object(card!['selected']);
    final sense = objects(card['senses'])
        .where((item) => sameSense(item, choice))
        .firstOrNull;
    return sense == null ? null : (sense: sense, note: card['note'] as String?);
  }

  bool sameSense(Json left, Json right) =>
      left['source'] == right['source'] && left['entry'] == right['entry'];

  Widget modelContext(String? note, {Json? sense}) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 6),
    child: DecoratedBox(
      decoration: BoxDecoration(
        border: BorderDirectional(start: BorderSide(color: edge, width: 2)),
      ),
      child: Padding(
        padding: const EdgeInsetsDirectional.only(start: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            label(
              t(
                sense == null
                    ? 'analysis.local_context'
                    : 'analysis.local_sense',
              ),
              size: 12,
            ),
            if (sense != null) ...[
              Text(sense['gloss'] as String),
              if (classificationLabels(sense) case final names
                  when names.isNotEmpty)
                label(names, size: 12),
              source(sense['source'] as String),
            ],
            if (note != null) Text(note),
          ],
        ),
      ),
    ),
  );

  Widget contextualAction(Json? data, {bool showPending = false}) {
    if (showPending && data?['state'] == 'pending') {
      return Semantics(
        liveRegion: true,
        child: label(t('analysis.preparing_context')),
      );
    }
    final key = switch (data?['state']) {
      'failed' => 'analysis.retry_context',
      'unavailable' when data?['canGenerate'] == true =>
        'analysis.generate_context',
      _ => null,
    };
    return key == null
        ? const SizedBox.shrink()
        : action(t(key), contextualCards.retry);
  }

  void resetTypingPreview() {
    practiceTimer?.cancel();
    practiceTimer = null;
    clearTypingFeedback();
    practiceDrain = null;
    pendingTyping.clear();
    typingPreviewPlan = null;
    projectedTyping.value = null;
    practiceRecovery = null;
    practiceStarted = false;
    practiceFrozen = false;
    practiceLeaving = null;
    startingPractice = null;
    foreground = false;
  }

  void refreshTypingPreview() {
    final authoritative = checkpoint;
    final currentLesson = lesson;
    final keys = pendingTyping
        .takeWhile((input) => input.key != null)
        .map((input) => input.key!)
        .toList();
    if (practiceRecovery != null ||
        authoritative == null ||
        currentLesson == null ||
        keys.isEmpty) {
      projectedTyping.value = null;
      return;
    }
    typingPreviewPlan ??= TypingPreviewPlan(
      currentLesson,
      studyInputKeys,
      studyRomajiRules,
    );
    final preview = typingPreviewPlan!.project(authoritative, keys);
    projectedTyping.value = preview;
    // A queued command ends the projected run before any keys behind it.
    if (preview != null && keys.length == pendingTyping.length) {
      finishTypingFeedback(pendingTyping.last.id, preview);
    }
  }

  void clearTypingFeedback() {
    inputAwaitingFeedback = null;
    typingErrorTimer?.cancel();
    typingErrorTimer = null;
    typingError.value = null;
  }

  void finishTypingFeedback(Object input, TypingVisualCursor cursor) {
    if (!identical(inputAwaitingFeedback, input)) return;
    // The authoritative reply can also consume this input if it was not projected.
    inputAwaitingFeedback = null;
    final selected = selection;
    if (!cursor.rejected ||
        cursor.complete ||
        selected == null ||
        !studying ||
        identical(practiceLeaving, selected) ||
        web.document.hidden) {
      return;
    }
    typingError.value = (
      selection: selected,
      session: checkpoint?['sessionId'],
      sentence: cursor.sentence,
      unit: cursor.unit,
    );
    typingErrorTimer = Timer(
      const Duration(milliseconds: 280),
      clearTypingFeedback,
    );
  }

  void revealTypingTarget() {
    if (!studying || !practiceStarted || typingRevealPending) return;
    final selected = selection;
    typingRevealPending = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      typingRevealPending = false;
      if (!mounted ||
          !studying ||
          !practiceStarted ||
          !identical(selection, selected) ||
          identical(practiceLeaving, selected) ||
          web.document.hidden ||
          !scroll.hasClients) {
        return;
      }
      final first = typingTargetStart.currentContext?.findRenderObject();
      final last = typingTargetEnd.currentContext?.findRenderObject() ?? first;
      if (first == null || last == null || !first.attached || !last.attached) {
        return;
      }
      final viewport = RenderAbstractViewport.maybeOf(first);
      if (viewport == null) return;
      final position = scroll.position;
      final start = viewport.getOffsetToReveal(first, 0).offset - 12;
      final inset = usingIme ? 74 : 12;
      var end = viewport.getOffsetToReveal(last, 1).offset + inset;
      if (end > start) {
        end = viewport.getOffsetToReveal(first, 1).offset + inset;
      }
      final desired = position.pixels > start
          ? start
          : position.pixels < end
          ? end
          : position.pixels;
      final offset = desired.clamp(
        position.minScrollExtent,
        position.maxScrollExtent,
      );
      if ((offset - position.pixels).abs() >= 1) scroll.jumpTo(offset);
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void creditPracticeClock(int amount) {
    final credited = amount.clamp(0, clock);
    clock -= credited;
    creditedClock += credited;
  }

  void tickPracticeClock(bool active) {
    final now = watch.elapsedMilliseconds;
    if (active && !foreground) lastActivity = now;
    if (active &&
        foreground &&
        now - lastTick <= 1000 &&
        now - lastActivity <= 120000) {
      clock += now - lastTick;
    }
    foreground = active;
    lastTick = now;
  }

  void startPracticeClock() {
    practiceFrozen = false;
    foreground = false;
    tickPracticeClock(
      practiceStarted &&
          studying &&
          web.document.hasFocus() &&
          !web.document.hidden,
    );
  }

  void loadPracticeCheckpoint(Json data, {Json? saved}) {
    checkpoint = saved ?? object(data['checkpoint']);
    final metrics = data['metrics'];
    studyMetrics = metrics is Map ? object(metrics) : null;
  }

  void loadPracticeStudy(Json data) {
    lesson = object(data['lesson']);
    loadPracticeCheckpoint(data);
    studyInputKeys = data['inputKeys'] as List?;
    final romajiRules = data['romajiRules'];
    studyRomajiRules = romajiRules is Map ? object(romajiRules) : null;
    studyPlanId = data['planId'] as String?;
    studyParseId = data['session']?['parseId'] as String?;
    studyStatus = data['session']?['status'] as String?;
    studyAudioAvailable = data['hasAudio'] as bool?;
    final nativeSpeech = data['nativeSpeech'];
    studyNativeSpeech = nativeSpeech is Map ? object(nativeSpeech) : null;
    final overviewSpeech = data['overviewSpeech'];
    studyOverviewSpeech = overviewSpeech is Map ? object(overviewSpeech) : null;
    typingPreviewPlan = null;
  }

  Future<Json?> resumePausedStudy(
    Json selected,
    Json saved,
    String? planId,
    String? status,
    bool Function() current,
  ) async {
    if (library?['canPausePracticeSessions'] != true ||
        planId == null ||
        saved['sessionId'] == null ||
        saved['complete'] == true ||
        status != 'paused')
      return null;
    try {
      return await engine.savePracticeStatus(
        selected,
        saved,
        planId,
        'inProgress',
        0,
        current,
      );
    } catch (failure) {
      if (!current() ||
          (practiceFailureCode(failure) != 'version_conflict' &&
              !isPracticeTransportFailure(failure)))
        rethrow;
      final latest = object(await engine.call('open', selected));
      if (latest['session']?['status'] == 'paused') rethrow;
      return latest;
    }
  }

  void applyPracticeActivation(Json? result) {
    if (result == null) return;
    if (result['lesson'] != null) {
      loadPracticeStudy(result);
    } else {
      loadPracticeCheckpoint(result);
      studyStatus = result['status'] as String? ?? 'inProgress';
    }
  }

  Future<void> startStudy() async {
    final selected = selection;
    if (archivedPractice != null ||
        selected == null ||
        checkpoint == null ||
        identical(startingPractice, selected))
      return;
    final returning = review;
    startingPractice = selected;
    bool current() =>
        mounted &&
        identical(selection, selected) &&
        identical(startingPractice, selected);
    try {
      if (returning && practiceFrozen) await flushPractice();
      if (!current()) return;
      final saved = checkpoint!;
      final loaded = overviewNeedsPractice
          ? await engine.openPracticeSelection(
              selected,
              preferences.inputProfile(lesson!['target'] as String),
              managed: library?['canManagePracticeSessions'] == true,
              current: current,
              sessionId: saved['sessionId'] as String?,
            )
          : null;
      if (!current() || (overviewNeedsPractice && loaded == null)) return;
      final result = await resumePausedStudy(
        selected,
        loaded == null ? saved : object(loaded['checkpoint']),
        loaded == null ? studyPlanId : loaded['planId'] as String?,
        loaded == null ? studyStatus : loaded['session']?['status'] as String?,
        current,
      );
      if (!current()) return;
      if (returning) {
        restoreOverviewCaller(activation: result);
        startPracticeClock();
        return;
      }
      stopSpeech();
      setState(() {
        if (loaded != null) loadPracticeStudy(loaded);
        applyPracticeActivation(result);
        overview = false;
        overviewNeedsPractice = false;
        review = false;
        page = 'practice';
        practiceStarted = !complete;
        startPracticeClock();
        if (scroll.hasClients) scroll.jumpTo(0);
      });
      focusPractice();
      revealTypingTarget();
      await lookup();
    } catch (failure) {
      if (current()) report(failure);
    } finally {
      if (current()) startingPractice = null;
    }
  }

  Future<void> reopenPractice(_PracticeRecovery recovery) async {
    bool current() =>
        mounted &&
        identical(selection, recovery.selection) &&
        practiceRecovery == recovery;
    if (!recovery.retainAfterPause) pendingTyping.clear();
    clearTypingFeedback();
    projectedTyping.value = null;
    final Json latest;
    try {
      latest = object(await engine.call('open', recovery.selection));
    } finally {
      if (current() && !recovery.retainAfterPause) pendingTyping.clear();
    }
    if (!current()) return;
    final saved = object(latest['checkpoint']);
    final previous = recovery.previous;
    final elapsedMs = recovery.elapsedMs;
    if (recovery.retainAfterPause &&
        (saved['sessionId'] != previous['sessionId'] ||
            saved['sentence'] != previous['sentence'] ||
            saved['unit'] != previous['unit'] ||
            saved['typed'] != previous['typed'] ||
            saved['complete'] != previous['complete'] ||
            saved['accepted'] != previous['accepted'] ||
            saved['errors'] != previous['errors'] ||
            (saved['sequence'] != previous['sequence'] &&
                !(saved['sequence'] == (previous['sequence'] as int) + 1 &&
                    latest['session']?['status'] == 'paused')))) {
      pendingTyping.clear();
    }
    final sessionChanged =
        saved['sessionId'] != null &&
        previous['sessionId'] != null &&
        saved['sessionId'] != previous['sessionId'];
    setState(() {
      if (sessionChanged) {
        creditPracticeClock(clock);
      } else if (elapsedMs != null &&
          saved['sessionId'] == previous['sessionId']) {
        final credited =
            ((saved['elapsedMs'] as int) - (previous['elapsedMs'] as int))
                .clamp(0, elapsedMs);
        creditPracticeClock(credited);
      }
      if (sessionChanged || saved['sentence'] != previous['sentence']) {
        analysis = '';
        analyzing = false;
        corpus = null;
        peek = false;
      }
      loadPracticeStudy(latest);
      if (studyStatus == 'paused') practiceFrozen = true;
      if (complete) focus = false;
      wordOverride = null;
      moreDefinitions = false;
      senses = [];
      practiceRecovery = null;
      refreshTypingPreview();
    });
    unawaited(lookup());
  }

  Future<void> persistPause(Json selected, _PracticeEdit pending) async {
    final previous = checkpoint!;
    final planId = studyPlanId;
    bool current() =>
        mounted &&
        identical(selection, selected) &&
        pendingTyping.isNotEmpty &&
        identical(pendingTyping.first.id, pending.id);
    if (planId == null ||
        previous['sessionId'] == null ||
        studyStatus == 'paused') {
      pendingTyping.removeAt(0);
      return;
    }
    final elapsedMs = (pending.timestamp - creditedClock).clamp(0, clock);
    try {
      final result = await engine.savePracticeStatus(
        selected,
        previous,
        planId,
        'paused',
        elapsedMs,
        current,
      );
      if (!current()) return;
      setState(() {
        pendingTyping.removeAt(0);
        loadPracticeCheckpoint(result);
        studyStatus = result['status'] as String? ?? 'paused';
        creditPracticeClock(elapsedMs);
        refreshTypingPreview();
      });
    } catch (failure) {
      if (!current()) return;
      pendingTyping.removeAt(0);
      final uncertain = isPracticeTransportFailure(failure);
      if (practiceFailureCode(failure) == 'version_conflict' || uncertain) {
        final recovery = (
          selection: selected,
          previous: previous,
          elapsedMs: uncertain ? elapsedMs : null,
          retainAfterPause: uncertain,
        );
        practiceRecovery = recovery;
        await reopenPractice(recovery);
      }
      if (mounted &&
          identical(selection, selected) &&
          !identical(practiceLeaving, selected))
        report(failure);
    }
  }

  Future<void> drainPractice(Json selected) async {
    bool active() => mounted && identical(selection, selected);
    while (active() && checkpoint != null && pendingTyping.isNotEmpty) {
      if (practiceRecovery case final _PracticeRecovery recovery) {
        await reopenPractice(recovery);
        return;
      }
      final pending = pendingTyping.first;
      final operation = pending.operation;
      final restart = operation == 'restart';
      if (complete && !restart) {
        pendingTyping.removeAt(0);
        continue;
      }
      if (operation == 'pause') {
        await persistPause(selected, pending);
        continue;
      }
      bool current() =>
          active() &&
          pendingTyping.isNotEmpty &&
          identical(pendingTyping.first.id, pending.id);
      final previous = checkpoint!;
      final sessionId = previous['sessionId'] as String?;
      final planId = studyPlanId;
      final plan = typingPreviewPlan ??= TypingPreviewPlan(
        lesson!,
        studyInputKeys,
        studyRomajiRules,
      );
      final keys =
          operation == 'input' &&
              sessionId != null &&
              planId != null &&
              plan.canCollect
          ? pendingTyping
                .takeWhile((input) => input.key != null)
                .take(32)
                .map((input) => input.key!)
                .toList()
          : const <String>[];
      final collection = keys.isEmpty ? null : plan.collect(previous, keys);
      final count = collection?.consumed ?? 1;
      final pendingTime = (pendingTyping[count - 1].timestamp - creditedClock)
          .clamp(0, clock);
      final localRejected = collection == null
          ? null
          : plan.project(previous, keys.take(count))?.rejected;
      final batch = collection?.batch;
      if (collection != null && batch == null) {
        final last = pendingTyping[count - 1];
        setState(() {
          pendingTyping.removeRange(0, count);
          finishTypingFeedback(
            last.id,
            visualCursor(previous, rejected: localRejected == true),
          );
          refreshTypingPreview();
        });
        continue;
      }
      final Json data;
      final replacing =
          restart &&
          sessionId != null &&
          library?['canManagePracticeSessions'] == true;
      try {
        if (replacing) {
          data = await engine.beginPractice(
            selected,
            preferences.inputProfile(lesson!['target'] as String),
            current,
            parseId: studyParseId,
            replace: {
              'sessionId': sessionId,
              'expectedVersion': previous['sequence'],
            },
          );
        } else if (batch != null) {
          data = await engine.practiceMutation(
            'savePracticeProgress',
            {
              ...batch,
              'selection': selected,
              'expectedVersion': previous['sequence'],
              'elapsedMs': pendingTime,
              'planId': planId,
            },
            sessionId: sessionId,
            current: current,
          );
        } else {
          data = await engine.practiceMutation(
            operation,
            {
              'selection': selected,
              'sequence': previous['sequence'],
              'key': ?pending.key,
              if (!restart) 'elapsedMs': pendingTime,
            },
            sessionId: sessionId,
            current: current,
          );
        }
      } catch (failure) {
        if (!current()) return;
        final uncertain =
            sessionId != null && isPracticeTransportFailure(failure);
        final recovery = (
          selection: selected,
          previous: previous,
          elapsedMs: uncertain && !restart ? pendingTime : null,
          retainAfterPause: false,
        );
        practiceRecovery = recovery;
        try {
          await reopenPractice(recovery);
        } catch (openFailure) {
          debugPrint(openFailure.toString());
        }
        if (active()) report(failure);
        continue;
      }
      if (!current()) return;
      if (replacing && data['session']?['current'] == false) {
        final _PracticeRecovery recovery = (
          selection: selected,
          previous: previous,
          elapsedMs: null,
          retainAfterPause: false,
        );
        practiceRecovery = recovery;
        await reopenPractice(recovery);
        continue;
      }
      final saved = object(data['checkpoint']);
      final displayed = projectedTyping.value ?? visualCursor(previous);
      final rejected = localRejected ?? (data['rejected'] == true);
      final last = pendingTyping[count - 1];
      final resetAttempt = restart || operation == 'retrySentence';
      final moved =
          resetAttempt ||
          previous['sentence'] != saved['sentence'] ||
          previous['unit'] != saved['unit'];
      setState(() {
        if (replacing) {
          loadPracticeStudy(data);
        } else {
          loadPracticeCheckpoint(data, saved: saved);
        }
        pendingTyping.removeRange(0, count);
        if (complete) focus = false;
        studyStatus = data['status'] as String? ?? studyStatus;
        if (restart) {
          practiceStarted = !complete;
          invalidatePracticeArchive(keepExpanded: true);
        }
        if ((restart || practiceFrozen) &&
            studyStatus != 'paused' &&
            !web.document.hidden &&
            !identical(practiceLeaving, selected) &&
            !pendingTyping.any((input) => input.operation == 'pause')) {
          startPracticeClock();
        }
        creditPracticeClock(pendingTime);
        finishTypingFeedback(last.id, visualCursor(saved, rejected: rejected));
        refreshTypingPreview();
        if (resetAttempt || previous['sentence'] != saved['sentence']) {
          analysis = '';
          analyzing = false;
          corpus = null;
          peek = false;
        }
        if (moved) {
          wordOverride = null;
          moreDefinitions = false;
          senses = [];
        }
      });
      if (rejected && preferences.enabled('hapticFeedback')) {
        unawaited(HapticFeedback.selectionClick());
      }
      if (replacing) focusPractice();
      final cursor = projectedTyping.value ?? visualCursor(checkpoint!);
      if (resetAttempt ||
          cursor.sentence != displayed.sentence ||
          cursor.unit != displayed.unit) {
        revealTypingTarget();
      }
      if (moved) unawaited(lookup());
    }
  }

  Future<void>? flushPractice() {
    practiceTimer?.cancel();
    practiceTimer = null;
    final selected = selection;
    if (!mounted ||
        selected == null ||
        checkpoint == null ||
        pendingTyping.isEmpty)
      return null;
    final running = practiceDrain;
    if (running != null && identical(running.selection, selected))
      return running.completion;
    final id = Object();
    final completion = Future<void>.microtask(() => drainPractice(selected))
        .catchError((Object failure) {
          if (!mounted || !identical(selection, selected)) return;
          if (practiceRecovery?.retainAfterPause != true) pendingTyping.clear();
          clearTypingFeedback();
          refreshTypingPreview();
          report(failure);
        })
        .whenComplete(() {
          if (!identical(practiceDrain?.id, id)) return;
          practiceDrain = null;
          if (mounted &&
              identical(selection, selected) &&
              pendingTyping.isNotEmpty &&
              practiceRecovery == null) {
            unawaited(flushPractice());
          }
        });
    practiceDrain = (selection: selected, id: id, completion: completion);
    return completion;
  }

  void mutate([String? key, String? command]) {
    final operation = command ?? (key == null ? 'restart' : 'input');
    if (archivedPractice != null ||
        selection == null ||
        checkpoint == null ||
        identical(practiceLeaving, selection) ||
        (practiceFrozen && web.document.hidden) ||
        (complete && operation != 'restart'))
      return;
    clearTypingFeedback();
    final id = Object();
    if (operation == 'input') inputAwaitingFeedback = id;
    pendingTyping.add((
      id: id,
      operation: operation,
      key: operation == 'input' ? key : null,
      timestamp: clock + creditedClock,
    ));
    refreshTypingPreview();
    if (operation == 'input') revealTypingTarget();
    final projected = projectedTyping.value;
    if (operation != 'input' ||
        studyPlanId == null ||
        checkpoint?['sessionId'] == null ||
        typingPreviewPlan?.canCollect != true ||
        pendingTyping.length >= 32 ||
        (projected != null && projected.sentence != lineIndex)) {
      unawaited(flushPractice());
    } else {
      practiceTimer ??= Timer(
        const Duration(milliseconds: 45),
        () => unawaited(flushPractice()),
      );
    }
  }

  Future<void>? pausePractice() {
    clearTypingFeedback();
    if (library?['canPausePracticeSessions'] != true ||
        !practiceStarted ||
        selection == null ||
        studyPlanId == null ||
        checkpoint?['sessionId'] == null ||
        complete)
      return flushPractice();
    if (!practiceFrozen) {
      tickPracticeClock(foreground && studying);
      practiceFrozen = true;
      foreground = false;
    }
    if (pendingTyping.lastOrNull?.operation != 'pause' &&
        (pendingTyping.isNotEmpty || studyStatus != 'paused')) {
      pendingTyping.add((
        id: Object(),
        operation: 'pause',
        key: null,
        timestamp: clock + creditedClock,
      ));
    }
    return flushPractice();
  }

  Future<void> speak({bool word = false}) async {
    if (!studying) return;
    final requested = address(word: word);
    if (requested == null) return;
    final scope = speechScope;
    await playSourceSpeech(
      requested,
      () =>
          speechScope == scope &&
          studying &&
          sameAddress(requested, address(word: word)),
    );
  }

  Future<void> playSourceSpeech(
    Json requested,
    bool Function() isCurrent,
  ) async {
    final line = requested['sentence'] as int;
    final unit = requested['unit'] as int?;
    if (!canSpeakAt(line, unit: unit)) return;
    final target = lesson!['target'] as String;
    final source = sentences[line];
    final text = unit == null
        ? sentenceSpeech(source, target)
        : wordSpeech(objects(source['units'])[unit], target);
    await playSpeech(
      text,
      target,
      engineAudio: hasRecording || hasNativeSpeech(line, unit)
          ? () async => await engine.call('speak', requested) as String
          : null,
      isCurrent: isCurrent,
    );
  }

  void stopSpeech() {
    audioRequest++;
    speakingSummary = false;
    speakingDiscoverPreview = null;
    audio?.pause();
    localSpeech.stop();
  }

  void stopDiscoverSpeech() {
    if (speakingDiscoverPreview != null) stopSpeech();
  }

  Future<bool> playWave(web.HTMLAudioElement player, bool waitForEnd) async {
    if (!waitForEnd) {
      await player.play().toDart;
      return true;
    }
    final done = Completer<bool>();
    void finish(bool ended) {
      if (!done.isCompleted) done.complete(ended);
    }

    final end = player.onEnded.listen((_) => finish(true));
    final pause = player.onPause.listen((_) => finish(player.ended));
    final error = player.onError.listen((_) => finish(false));
    try {
      await player.play().toDart;
      final ended = await done.future;
      if (player.error case final web.MediaError failure) {
        throw StateError(failure.message);
      }
      return ended;
    } finally {
      await Future.wait([end.cancel(), pause.cancel(), error.cancel()]);
    }
  }

  Future<void> playSpeech(
    String text,
    String language, {
    Future<String> Function()? engineAudio,
    Iterable<Future<String> Function()>? sequence,
    required bool Function() isCurrent,
    bool summary = false,
    _DiscoverPreview? discover,
  }) async {
    stopSpeech();
    speakingSummary = summary;
    speakingDiscoverPreview = discover;
    final request = audioRequest;
    bool current() => mounted && audioRequest == request && isCurrent();
    void failed(Object failure) {
      if (current()) report(failure, 'draft.sound_error');
    }

    if (engineAudio != null || sequence != null) {
      var played = false;
      web.HTMLAudioElement? player;
      try {
        for (final load in sequence ?? [engineAudio!]) {
          if (!current()) return;
          final clip = await load();
          if (!current()) return;
          player = web.HTMLAudioElement()..src = clip;
          audio = player;
          if (!await playWave(player, sequence != null)) return;
          played = true;
        }
        return;
      } catch (failure) {
        if (current() &&
            (played ||
                (player?.currentTime ?? 0) > 0 ||
                !localSpeech.speak(text, language, failed))) {
          failed(failure);
        }
        return;
      }
    }
    localSpeech.speak(text, language, failed);
  }

  Future<void> loadExamples() async {
    final requested = address();
    if (requested == null) return;
    try {
      final examples = objects(await engine.call('examples', requested));
      if (mounted && sameAddress(requested, address()))
        setState(() => corpus = examples);
    } catch (failure) {
      if (mounted && sameAddress(requested, address())) report(failure);
    }
  }

  Future<void> generate() async {
    final requested = address();
    if (requested == null || analyzing) return;
    setState(() => analyzing = true);
    try {
      final result = await engine.call('analyze', requested) as String;
      if (mounted && sameAddress(requested, address())) {
        setState(() => analysis = result);
      }
    } catch (failure) {
      if (mounted && sameAddress(requested, address())) report(failure);
    } finally {
      if (mounted && sameAddress(requested, address())) {
        setState(() => analyzing = false);
      }
    }
  }

  KeyEventResult onKey(KeyEvent event) {
    final studyContext = practiceFocus.context;
    if (!studying ||
        studyContext == null ||
        ModalRoute.isCurrentOf(studyContext) == false ||
        event is KeyUpEvent ||
        (usingIme && !capture.value.composing.isCollapsed)) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent) lastActivity = watch.elapsedMilliseconds;
    final key = event.logicalKey;
    final keyboard = HardwareKeyboard.instance;
    if (key == LogicalKeyboardKey.escape && focus) {
      if (event is KeyRepeatEvent || Tooltip.dismissAllToolTips()) {
        return KeyEventResult.handled;
      }
      final restoreControl = !inputFocus.hasFocus;
      if (peek) {
        dismissFocusLookup(restoreControl: restoreControl);
      } else {
        switchFocusMode(restoreControl: restoreControl);
      }
      return KeyEventResult.handled;
    }
    final binding = keyChord(event);
    final action = preferences.shortcuts.entries
        .where((entry) => entry.value == binding)
        .firstOrNull
        ?.key;
    final primaryFocus = FocusManager.instance.primaryFocus;
    if (action != null &&
        (binding != 'Tab' ||
            primaryFocus == inputFocus ||
            (!focus &&
                (primaryFocus == practiceFocus ||
                    primaryFocus is FocusScopeNode)))) {
      if (event is KeyRepeatEvent) return KeyEventResult.handled;
      switch (action) {
        case 'speakSentence':
          unawaited(speak());
        case 'speakWord':
          unawaited(speak(word: true));
        case 'toggleTranslation':
          if (!focus) setState(() => translation = !translation);
        case 'retrySentence' || 'skipWord':
          mutate(null, action);
      }
      return KeyEventResult.handled;
    }
    if (usingIme ||
        keyboard.isAltPressed ||
        keyboard.isControlPressed ||
        keyboard.isMetaPressed)
      return KeyEventResult.ignored;
    final usage = event.physicalKey.usbHidUsage;
    final dubeolsik =
        lesson?['target'] == 'ko' && usage >= 0x00070004 && usage <= 0x0007001d;
    final character = dubeolsik
        ? String.fromCharCode(
            (keyboard.isShiftPressed ? 65 : 97) + usage - 0x00070004,
          )
        : event.character;
    if (character == null || !RegExp(r'^[ -~]$').hasMatch(character)) {
      return KeyEventResult.ignored;
    }
    final focusedContext = primaryFocus?.context;
    if (character == ' ' &&
        primaryFocus != inputFocus &&
        focusedContext != null &&
        Actions.handler(focusedContext, const ActivateIntent()) != null) {
      return KeyEventResult.ignored;
    }
    if (!nativeAndroid &&
        !nativeIos &&
        preferences.enabled('hideSoftKeyboard') &&
        !event.synthesized &&
        inputFocus.hasFocus &&
        touchTyping) {
      inputFocus.unfocus();
    }
    mutate(character);
    return KeyEventResult.handled;
  }

  void changeTarget(String? value) {
    if (value == null) return;
    setState(() {
      if (preferences.target != value) invalidatePracticeArchive();
      preferences.target = value;
      discoverSource = '';
      discoverPreview = null;
      preferences.save();
      clearStudy();
    });
    if (page == 'discover') unawaited(loadDiscovery());
  }

  void changeReference(String value) {
    setState(() {
      referenceOverride = value;
      moreDefinitions = false;
      analysis = '';
      analyzing = false;
      corpus = null;
      senses = [];
    });
    lookup();
  }

  int get elapsed => (checkpoint?['elapsedMs'] as int? ?? 0) + clock;

  String duration(int milliseconds) {
    final seconds = milliseconds ~/ 1000;
    return [
      seconds ~/ 60,
      seconds % 60,
    ].map((value) => value.toString().padLeft(2, '0')).join(':');
  }

  int? practiceMetric(String key) {
    final value = studyMetrics?[key];
    return value is int && value >= 0 ? value : null;
  }

  String get paceUnit => t('settings.typing.${preferences.pace}');

  int? pace(int milliseconds) {
    final count = practiceMetric(
      preferences.pace == 'wpm' ? 'typedWords' : 'typedCharacters',
    );
    if (milliseconds < 1000 || count == null || count == 0) return null;
    return (count * 60000 / milliseconds).round();
  }

  Set<(int, int)> get skippedUnits => {
    for (final pair in checkpoint?['skipped'] as List? ?? const [])
      (pair[0] as int, pair[1] as int),
  };

  int? get accuracy {
    final accepted = checkpoint!['accepted'] as int;
    final errors = checkpoint!['errors'] as int;
    return accepted + errors == 0
        ? null
        : (100 * accepted / (accepted + errors)).round();
  }

  void changeLocale(String? value) {
    if (value == null) return;
    setState(() {
      locale = value;
      web.window.localStorage.setItem('locale', value);
    });
  }

  void applyRestoredPreferences(Json restored) {
    resetTypingPreview();
    invalidatePracticeArchive();
    final saved = object(restored['preferences']);
    locale = saved['locale'] as String;
    preferences = Preferences(object(saved['study']));
    if (page != 'backup') settingsTarget = preferences.target;
    try {
      preferences.save();
      web.window.localStorage.setItem('locale', locale);
      unawaited(
        engine
            .call('acknowledgeRestore', {'generation': restored['generation']})
            .then<void>(
              (_) {},
              onError: (Object failure) => debugPrint(failure.toString()),
            ),
      );
    } catch (failure) {
      debugPrint(failure.toString());
    }
  }

  void openBackup() {
    backupReturn = settingsOrigin();
    setState(() => page = 'backup');
    restoreScroll(0, keyboardFocus ? backupBackFocus : null);
  }

  void closeBackup() {
    final origin = backupReturn;
    if (origin == null) return;
    backupReturn = null;
    restoreSettings(origin, backupEntryFocus, revealFocus: true);
  }

  Widget backupSettings() => BackupPanel(
    engine: engine,
    t: t,
    nativeSave: library?['canSaveStudyExport'] == true,
    nativeOpen: library?['canChooseStudyBackup'] == true,
    preferences: () => {'locale': locale, 'study': preferences.data},
    accent: accent,
    border: edge,
    backFocus: backupBackFocus,
    onBack: closeBackup,
    onRestored: (restored) async {
      if (!mounted) return;
      setState(() {
        applyRestoredPreferences(restored);
        storageSnapshot = null;
      });
      await load();
    },
  );

  Future<void> navigate(
    String destination, {
    SettingsReturn? fromSettings,
  }) async {
    stopDiscoverSpeech();
    final request = ++libraryNavigation;
    final selected = selection;
    if (practiceStarted) practiceLeaving = selected;
    if (pausePractice() case final Future<void> saving) {
      await saving;
      if (!mounted ||
          request != libraryNavigation ||
          !identical(selection, selected))
        return;
    }
    resourceRecoveryRequest++;
    final analysisOrigin = analysisReturn;
    setState(() {
      clearStudy();
      settingsResourceReturn = fromSettings;
      if (fromSettings?.page == 'analysis-settings')
        analysisReturn = analysisOrigin;
      storageRoutes.clear();
      storageReturnRoute = null;
      storageSnapshot = null;
      storageLoadFailed = false;
      storageRequest++;
      resourceTransferOpen = false;
      recoveredResourceImport = null;
      resourceImportPackId = null;
      resourceImportKind = null;
      resourceImportVariant = null;
      resourceRecommendation = null;
      page = destination;
      if (destination == 'favorites') {
        personalEntry = (
          kind: 'favorites',
          target: null,
          selection: null,
          title: null,
          incomingRelation: null,
        );
      }
    });
    if (fromSettings != null) {
      restoreScroll(
        0,
        fromSettings.keyboard ? settingsResourcesBackFocus : null,
      );
    }
    load();
    if (destination == 'practice') unawaited(refreshExpandedArchive());
    if (destination == 'resources') {
      unawaited(loadStorage());
      unawaited(restoreResourceImport());
    }
    if (destination == 'discover') unawaited(loadDiscovery());
  }

  void openMistakes(FocusNode caller, {bool current = false}) {
    if (archivedPractice != null) return;
    final selected = current ? reviewSelection() ?? selection : null;
    final lessonLanguage = lesson?['target'] as String?;
    final language = current && lessonLanguage != null
        ? lessonLanguage
        : preferences.target;
    final available = tracks.where((track) => track['target'] == language);
    final track =
        available
            .where(
              (track) =>
                  track['id'] == selected?['trackId'] ||
                  track['reference'] == reference,
            )
            .firstOrNull ??
        available.firstOrNull;
    if (track == null) return;
    final keyboard = keyboardFocus;
    final offset = scrollOffset;
    stopSpeech();
    inputFocus.unfocus();
    reviewState.nextLessonRequest = null;
    setState(
      () => mistakeDrill = (
        request: {
          'trackId': track['id'],
          if (selected != null) 'selection': selected,
        },
        language: language,
        caller: caller,
        keyboard: keyboard,
        scroll: offset,
      ),
    );
    restoreScroll();
  }

  void closeMistakes() {
    final drill = mistakeDrill;
    if (drill == null) return;
    final caller = drill.keyboard || keyboardFocus ? drill.caller : null;
    setState(() => mistakeDrill = null);
    restoreScroll(drill.scroll, caller);
  }

  String discoverSourceName(String key) {
    if (key == 'pack:aozora') return t('discover.source.aozora');
    if (key == _customImportsSource) return t('discover.source.custom_imports');
    final feed = discoverFeeds.where((item) => item['id'] == key).firstOrNull;
    final name = feed?['name'] as String? ?? sources[key]?['name'] as String?;
    if (name != null) return name;
    for (final lesson in [
      ...objects(library?['lessons'] ?? []),
      ...removedArticleCopies,
    ]) {
      final saved = lesson['feed'];
      if (saved?['sourceName'] case final String name
          when saved['sourceId'] == key) {
        return name;
      }
    }
    return t(
      const {
            'local-text': 'import.article.paste_text',
            'local-file': 'import.article.local_file',
            'local-url': 'import.article.url',
            'local-feed': 'settings.news_sources',
          }[key] ??
          'discover.all_sources',
    );
  }

  String discoverLessonSource(Json item) {
    if (item['feed']?['sourceId'] case final String id) return id;
    final id = item['source'] as String;
    if (sources[id]?['discoverGroup'] case final String group) return group;
    return switch (id) {
      'aozora' || 'aozora-miyazawa' => 'pack:aozora',
      'voa-lesson-2' || 'voa-lesson-3' => 'voa-lesson-1',
      final source => source,
    };
  }

  List<Json> get removedArticleCopies =>
      objects(library?['removedArticleCopies'] ?? []);

  void focusOfflineCopy(String id) {
    if (!mounted || page != 'discover') return;
    setState(() => offlineFocusArticle = id);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final anchor = offlineCopyFocus.context;
      if (mounted && page == 'discover' && anchor?.mounted == true) {
        unawaited(
          Scrollable.ensureVisible(
            anchor!,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
          ),
        );
        offlineCopyFocus.requestFocus();
      }
    });
  }

  Future<void> manageOfflineCopy(BuildContext context, Json item) async {
    final id = item['id'] as String;
    final name = item['title'] as String;
    final keyboard = keyboardFocus;
    final address = {'articleId': id, 'revision': item['revision']};
    final status = engine.call('offlineArticleCopyStatus', address);
    var removing = false;
    String? failureKey;
    final removed = await showDialog<bool>(
      context: context,
      builder: (dialog) => StatefulBuilder(
        builder: (context, update) => FutureBuilder<dynamic>(
          future: status,
          builder: (context, snapshot) {
            final checked = snapshot.data as Map?;
            final problem =
                failureKey ??
                (snapshot.hasError || checked?['available'] == false
                    ? 'discover.offline.remove_failed'
                    : checked?['removable'] == false
                    ? 'discover.offline.protected'
                    : null);
            final ready = problem == null && checked?['removable'] == true;
            return PopScope(
              canPop: !removing,
              child: AlertDialog(
                title: Text(t('discover.offline.remove')),
                scrollable: true,
                content: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      name,
                      style: const TextStyle(fontWeight: FontWeight.w600),
                    ),
                    const SizedBox(height: 8),
                    Semantics(
                      liveRegion: true,
                      child: Text(
                        t(
                          problem ??
                              (removing
                                  ? 'discover.offline.removing'
                                  : ready
                                  ? 'discover.offline.confirm_body'
                                  : 'draft.loading'),
                        ),
                      ),
                    ),
                  ],
                ),
                actions: [
                  TextButton(
                    autofocus: true,
                    onPressed: removing
                        ? null
                        : () => Navigator.of(dialog).pop(false),
                    child: Text(
                      t(problem == null ? 'common.cancel' : 'common.done'),
                    ),
                  ),
                  if (ready)
                    TextButton(
                      onPressed: removing
                          ? null
                          : () async {
                              update(() => removing = true);
                              try {
                                await engine.call(
                                  'removeOfflineArticleCopy',
                                  address,
                                );
                                if (dialog.mounted)
                                  Navigator.of(dialog).pop(true);
                              } catch (failure) {
                                debugPrint(failure.toString());
                                if (dialog.mounted)
                                  update(() {
                                    removing = false;
                                    failureKey =
                                        practiceFailureCode(failure) ==
                                            'article_copy_retained'
                                        ? 'discover.offline.protected'
                                        : 'discover.offline.remove_failed';
                                  });
                              }
                            },
                      style: TextButton.styleFrom(
                        foregroundColor: Theme.of(context).colorScheme.error,
                      ),
                      child: Text(t('discover.offline.remove')),
                    ),
                ],
              ),
            );
          },
        ),
      ),
    );
    if (removed == true && mounted) await load();
    if (keyboard) focusOfflineCopy(id);
  }

  Future<void> downloadOfflineCopy(Json item) async {
    final id = item['articleId'] as String;
    if (offlineDownloads.containsKey(id) && offlineDownloads[id] == null)
      return;
    final keyboard = keyboardFocus;
    setState(() => offlineDownloads[id] = null);
    try {
      await engine.call('recoverOfflineArticleCopy', {
        'articleId': id,
        'revision': item['revision'],
      });
      if (!mounted) return;
      setState(() => offlineDownloads.remove(id));
      await load();
      if (mounted && page == 'discover') await loadDiscovery();
    } catch (failure) {
      debugPrint(failure.toString());
      if (!mounted) return;
      setState(
        () => offlineDownloads[id] =
            articleAccessMessage(practiceFailureCode(failure)) ??
            'discover.offline.download_failed',
      );
    }
    if (keyboard) focusOfflineCopy(id);
  }

  Widget removedCopyCard(Json item) {
    final id = item['articleId'] as String;
    final name = item['title'] as String;
    final failure = offlineDownloads[id];
    final loading = offlineDownloads.containsKey(id) && failure == null;
    final feed = item['feed'];
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(name, size: 17),
          const SizedBox(height: 5),
          discoverMetadata([
            item['author'] as String,
            feed?['sourceName'] as String? ??
                discoverSourceName(discoverLessonSource(item)),
            if (publicationDate(feed?['publishedAt']) case final String date)
              date,
          ], level: feed?['difficulty'] as String?),
          const SizedBox(height: 8),
          Semantics(
            liveRegion: true,
            child: label(
              t(
                loading
                    ? 'discover.offline.downloading'
                    : 'discover.offline.removed',
              ),
            ),
          ),
          if (failure != null)
            Semantics(liveRegion: true, child: Text(t(failure))),
          if (offersArticlePublisherLink(failure))
            source(
              item['source'] as String,
              external: item['sourceUrl'] as String,
              caption: t('import.article.open_publisher'),
            ),
          const SizedBox(height: 8),
          action(
            t('discover.offline.download'),
            loading || library?['canImportUrl'] != true
                ? null
                : () => downloadOfflineCopy(item),
            semanticsLabel: t('discover.offline.download_named', {
              'title': name,
            }),
            focusNode: offlineFocusArticle == id ? offlineCopyFocus : null,
          ),
        ],
      ),
    );
  }

  String? publicationDate(dynamic timestamp) =>
      timestamp is int && timestamp.abs() <= 8640000000000000
      ? DateTime.fromMillisecondsSinceEpoch(
          timestamp,
          isUtc: true,
        ).toIso8601String().split('T').first
      : null;

  Widget discoverMetadata(List<String> details, {String? level}) => Wrap(
    spacing: 12,
    runSpacing: 4,
    crossAxisAlignment: WrapCrossAlignment.center,
    children: [
      if (level != null && level.isNotEmpty)
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
          decoration: BoxDecoration(
            border: Border.all(color: edge),
            borderRadius: BorderRadius.circular(12),
          ),
          child: label(level, size: 13),
        ),
      for (final detail in details.where((value) => value.isNotEmpty))
        label(detail, size: 13),
    ],
  );

  Widget feedMetadata(Json item) {
    final sourceId = item['sourceId'] as String;
    final source = discoverFeeds
        .where((feed) => feed['id'] == sourceId)
        .firstOrNull;
    return discoverMetadata([
      discoverSourceName(sourceId),
      if (publicationDate(item['publishedAt']) case final String date) date,
    ], level: source?['difficulty'] as String?);
  }

  Json? discoverDetailsFor(_DiscoverKind kind, Json item) =>
      discoveryLanguage == item['target']
      ? discoverDetails[(
          kind.name,
          item['id'] as String,
          item['revision'] as int,
        )]
      : null;

  Iterable<String> discoverLength(
    _DiscoverKind kind,
    Json item, {
    int? characters,
  }) sync* {
    final details = discoverDetailsFor(kind, item);
    if ((details?['characters'] ?? characters) case final int count) {
      yield t('portion.character_count', {'count': count});
    }
    if (details?['estimate'] case final Map estimate) {
      final min = (estimate['minMinutes'] as int) ~/ 60;
      final max = ((estimate['maxMinutes'] as int) + 59) ~/ 60;
      yield min == 0
          ? estimateText(t, object(estimate))
          : min == max
          ? t('discover.estimated_hours', {'hours': min})
          : t('discover.estimated_hour_range', {'min': min, 'max': max});
    }
  }

  String? discoverUrl(String value) {
    final input = value.trim();
    if (!input.toLowerCase().startsWith('https://')) return null;
    try {
      final url = web.URL(input)..hash = '';
      return url.href;
    } on Object {
      return null;
    }
  }

  bool matchesPublicUrl(String url, Object? addresses) => switch (addresses) {
    String address => url == address,
    Map urls => url == urls['requested'] || url == urls['resolved'],
    _ => false,
  };

  bool matchesDiscovery(
    String name,
    String author,
    String source, {
    String? sourceName,
    Object? urls,
  }) {
    if (discoverSource.isNotEmpty &&
        discoverSource != _discoverFilterKey(source)) {
      return false;
    }
    final url = discoverUrl(discoverSearch.text);
    if (url != null) return matchesPublicUrl(url, urls);
    final query = discoverSearch.text.trim().toLowerCase();
    return [
      name,
      author,
      sourceName ?? discoverSourceName(source),
    ].any((text) => text.toLowerCase().contains(query));
  }

  void submitDiscoverSearch(String text) {
    final input = text.trim();
    if (!input.toLowerCase().startsWith('https://')) return;
    final url = discoverUrl(input) ?? input;
    final matches = objects(library!['lessons']).where(
      (item) =>
          item['target'] == preferences.target &&
          item['historical'] != true &&
          matchesPublicUrl(url, item['sourceUrls']),
    );
    final saved =
        matches
            .where(
              (item) =>
                  discoverSource ==
                  _discoverFilterKey(discoverLessonSource(item)),
            )
            .firstOrNull ??
        matches.firstOrNull;
    if (saved != null) {
      if (discoverSource.isNotEmpty &&
          discoverSource != _discoverFilterKey(discoverLessonSource(saved))) {
        setState(() => discoverSource = '');
      }
      unawaited(
        open(saved, source: discoverImportSource(_LibraryArticleAction.search)),
      );
      return;
    }
    final removed = removedArticleCopies
        .where(
          (item) =>
              item['target'] == preferences.target &&
              matchesPublicUrl(url, item['sourceUrls'] ?? item['sourceUrl']),
        )
        .firstOrNull;
    if (removed != null) {
      if (discoverSource.isNotEmpty &&
          discoverSource != _discoverFilterKey(discoverLessonSource(removed))) {
        setState(() => discoverSource = '');
      }
      focusOfflineCopy(removed['articleId'] as String);
      return;
    }
    if (library?['canImportUrl'] == true) {
      openArticleImport(
        discoverImportSource(_LibraryArticleAction.search),
        url: input,
      );
    }
  }

  void clearHiddenDiscoverPreview() {
    final current = discoverPreview;
    if (current == null) return;
    final item = current.item;
    final fromFeed = current.kind == _DiscoverKind.feed;
    if (current.target != preferences.target ||
        (fromFeed &&
            !discoverArticles.any(
              (item) => current.includes(_DiscoverKind.feed, item),
            )) ||
        !matchesDiscovery(
          item['title'] as String,
          item['author'] as String? ?? '',
          fromFeed ? item['sourceId'] as String : discoverLessonSource(item),
          sourceName: item['feed']?['sourceName'] as String?,
          urls: fromFeed ? item['url'] : item['sourceUrls'],
        )) {
      stopDiscoverSpeech();
      discoverPreview = null;
    }
  }

  Future<void> selectDiscoverPreview(_DiscoverKind kind, Json item) async {
    final previous = discoverPreview;
    stopDiscoverSpeech();
    if (previous?.includes(kind, item) == true) {
      setState(() => discoverPreview = null);
      return;
    }
    final current = _DiscoverPreview(kind, item, preferences.target);
    setState(() => discoverPreview = current);
    if (kind == _DiscoverKind.feed) return;
    final available = tracks.where(
      (track) => track['target'] == current.target,
    );
    final track =
        available.where((item) => item['reference'] == reference).firstOrNull ??
        available.first;
    final request = {
      'trackId': track['id'],
      'articleId': item['id'],
      'revision': item['revision'],
      'kind': kind.name,
    };
    current.request = request;
    final Json data;
    try {
      data = object(await engine.call('discoverPreview', request));
      if (!mounted || !identical(discoverPreview, current)) return;
      setState(() => current.data = data);
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted && identical(discoverPreview, current)) {
        setState(() => current.failed = true);
      }
      return;
    }
  }

  void updateVisibleDiscoverPreview(_DiscoverPreview? preview) {
    visibleDiscoverPreview = preferences.enabled('summary') ? preview : null;
    if (!identical(speakingDiscoverPreview, visibleDiscoverPreview)) {
      stopDiscoverSpeech();
    }
  }

  Future<void> speakDiscoverSummary(
    _DiscoverPreview preview,
    String text,
  ) async {
    final request = preview.request;
    bool current() =>
        identical(visibleDiscoverPreview, preview) &&
        identical(discoverPreview, preview) &&
        page == 'discover' &&
        !web.document.hidden;
    if (request == null || !current()) return;
    await playSpeech(
      text,
      preview.target,
      engineAudio: preview.data?['summaryAudio'] == true
          ? () async =>
                await engine.call('speakDiscoverSummary', request) as String
          : null,
      isCurrent: current,
      discover: preview,
    );
  }

  VoidCallback? openDiscoverFeed(Json item, LibraryArticleSource source) =>
      library?['canImportUrl'] == true
      ? () => openArticleImport(
          source,
          url: item['url'] as String,
          feed: {'sourceId': item['sourceId'], 'itemId': item['itemId']},
          fetch: true,
        )
      : null;

  List<Json> get visibleFeeds => discoveryLanguage != preferences.target
      ? []
      : discoverFeeds
            .where(
              (item) =>
                  item['enabled'] == true &&
                  (discoverSource.isEmpty || item['id'] == discoverSource),
            )
            .toList();

  Future<void> loadDiscovery() async {
    final target = preferences.target;
    final request = ++discoveryRequest;
    final snapshot = feedSnapshotVersion;
    try {
      final results = await Future.wait([
        engine.call('listFeeds', {'language': target}),
        engine
            .call('listFeedArticles', {'language': target})
            .then<(List<Json>, Object?)>(
              (value) => (objects(value), null),
              onError: (Object failure) => (<Json>[], failure),
            ),
        engine
            .call('listDiscoverDetails', {
              'language': target,
              'unit': savedDailyTarget(target).unit,
              'inputProfile': preferences.inputProfile(target),
            })
            .catchError((Object failure) {
              debugPrint(failure.toString());
              return <Json>[];
            }),
      ]);
      if (!mounted ||
          page != 'discover' ||
          preferences.target != target ||
          request != discoveryRequest) {
        return;
      }
      final changedLanguage = discoveryLanguage != target;
      final useCache =
          changedLanguage ||
          (!refreshingDiscovery && snapshot == feedSnapshotVersion);
      final (cached, cacheFailure) = results[1] as (List<Json>, Object?);
      if (useCache && cacheFailure != null) throw cacheFailure;
      setState(() {
        if (changedLanguage) {
          failedFeeds = 0;
          refreshingDiscovery = false;
        }
        discoveryLanguage = target;
        discoverFeeds = objects(results[0]);
        if (useCache) discoverArticles = cached;
        if (!availableDiscoverySources(target).contains(discoverSource)) {
          discoverSource = '';
        }
        clearHiddenDiscoverPreview();
        discoverDetails = {
          for (final item in objects(results[2]))
            (
              item['kind'] as String,
              item['articleId'] as String,
              item['revision'] as int,
            ): item,
        };
      });
      if (discoverSourceDialogOpen) updateDiscoverSourceChoices(target);
    } catch (failure) {
      if (mounted &&
          page == 'discover' &&
          preferences.target == target &&
          request == discoveryRequest) {
        report(failure);
      }
    }
  }

  Future<void> refreshDiscovery() async {
    if (refreshingDiscovery || library?['canImportUrl'] != true) return;
    final target = preferences.target;
    if (discoveryLanguage != target) return;
    final ids = visibleFeeds.map((item) => item['id'] as String).toList();
    var snapshot = ++feedSnapshotVersion;
    bool current() =>
        mounted &&
        page == 'discover' &&
        preferences.target == target &&
        snapshot == feedSnapshotVersion;
    setState(() {
      refreshingDiscovery = true;
      failedFeeds = 0;
    });
    try {
      var failed = 0;
      for (var start = 0; start < ids.length; start += 4) {
        final result = object(
          await engine.call('refreshFeeds', {
            'sourceIds': ids.skip(start).take(4).toList(),
          }),
        );
        failed += objects(result['statuses'])
            .where((item) => item['error'] != null)
            .length;
        if (!current()) return;
      }
      final cached = objects(
        await engine.call('listFeedArticles', {'language': target}),
      );
      if (!current()) return;
      setState(() {
        snapshot = ++feedSnapshotVersion;
        discoverArticles = cached;
        failedFeeds = failed;
        clearHiddenDiscoverPreview();
      });
    } catch (failure) {
      if (current()) report(failure);
    } finally {
      if (mounted &&
          preferences.target == target &&
          snapshot == feedSnapshotVersion) {
        setState(() => refreshingDiscovery = false);
      }
    }
  }

  void openArticleImport(
    LibraryArticleSource source, {
    String? url,
    Json? feed,
    bool fetch = false,
  }) {
    stopDiscoverSpeech();
    final caller = (
      scroll: scrollOffset,
      keyboard: keyboardFocus,
      source: source,
    );
    setState(() {
      articleImportVisit++;
      importCaller = caller;
      page = 'import';
      pendingImportUrl = url;
      pendingImportFeed = feed;
      fetchImportImmediately = fetch;
      pendingArticleEdit = null;
      pendingArticleTitle = null;
      pendingArticleText = null;
    });
    restoreScroll();
  }

  Future<void> editLocalArticle(Json item, LibraryArticleSource source) async {
    stopDiscoverSpeech();
    final from = page;
    final currentLibrary = library;
    final caller = (
      scroll: scrollOffset,
      keyboard: keyboardFocus,
      source: source,
    );
    final visit = ++articleImportVisit;
    try {
      final loaded = object(
        await engine.call('loadArticle', {
          'articleId': item['id'],
          'revision': item['revision'],
        }),
      );
      if (!mounted ||
          page != from ||
          library != currentLibrary ||
          visit != articleImportVisit) {
        return;
      }
      setState(() {
        importCaller = caller;
        pendingArticleEdit = {
          'articleId': item['id'],
          'expectedRevision': item['revision'],
        };
        pendingArticleTitle = item['title'] as String;
        pendingArticleText = loaded['body'] as String;
        pendingImportUrl = null;
        pendingImportFeed = null;
        fetchImportImmediately = false;
        page = 'import';
      });
      restoreScroll();
    } catch (failure) {
      if (mounted && page == from) report(failure);
    }
  }

  bool get viewingStorage => page == 'resources' || storageRoutes.isNotEmpty;

  void scheduleStorageRefresh() {
    storageRefresh?.cancel();
    if (!viewingStorage ||
        web.document.hidden ||
        storageSnapshot?['compactionPending'] != true) {
      return;
    }
    storageRefresh = Timer(const Duration(seconds: 5), () {
      if (!mounted || !viewingStorage || web.document.hidden) return;
      if (resourceTransferOpen) {
        scheduleStorageRefresh();
      } else {
        unawaited(loadStorage(background: true));
      }
    });
  }

  Future<void> loadStorage({bool background = false}) async {
    storageRefresh?.cancel();
    final request = ++storageRequest;
    try {
      final data = object(await engine.call('getStorageOverview'));
      if (!mounted || !viewingStorage || request != storageRequest) return;
      if (background &&
          !storageLoadFailed &&
          data['generation'] == storageSnapshot?['generation']) {
        storageSnapshot = data;
      } else {
        final focus = FocusManager.instance.primaryFocus;
        final fromInventory =
            focus?.context?.findAncestorWidgetOfExactType<StorageScreen>() !=
            null;
        final visit = storageRoutes.lastOrNull;
        setState(() {
          storageSnapshot = data;
          storageLoadFailed = false;
        });
        if (fromInventory && keyboardFocus) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted &&
                viewingStorage &&
                request == storageRequest &&
                storageRoutes.lastOrNull == visit &&
                focus?.context?.mounted != true) {
              storageFallbackFocus.requestFocus();
            }
          });
        }
      }
      scheduleStorageRefresh();
    } catch (failure) {
      debugPrint('Could not refresh the storage inventory: $failure');
      if (!mounted || !viewingStorage || request != storageRequest) return;
      if (!storageLoadFailed) setState(() => storageLoadFailed = true);
      scheduleStorageRefresh();
    }
  }

  void openResourceTransfer({
    String? packId,
    String? kind,
    String? variant,
    bool recommended = false,
  }) {
    resourceRecoveryRequest++;
    resourceTransferScroll = scrollOffset;
    resourceTransferKeyboard = keyboardFocus;
    setState(() {
      error = '';
      resourceTransferOpen = true;
      recoveredResourceImport = null;
      resourceImportPackId = packId;
      resourceImportKind = kind;
      resourceImportVariant = variant;
      resourceRecommendation = recommended ? packId : null;
    });
    restoreScroll();
  }

  Future<void> restoreResourceImport() async {
    final destination = page;
    if ((destination != 'practice' && destination != 'resources') ||
        (library?['canImportResources'] != true &&
            library?['canImportModels'] != true &&
            library?['canImportTranslationModels'] != true &&
            library?['canImportSpeechModels'] != true)) {
      return;
    }
    final request = ++resourceRecoveryRequest;
    bool current() =>
        mounted &&
        request == resourceRecoveryRequest &&
        page == destination &&
        !resourceTransferOpen &&
        selection == null &&
        personalEntry == null &&
        mistakeDrill == null &&
        storageRoutes.isEmpty;
    final pending = readPendingResourceImport();
    if (pending == null || !current()) return;
    final installed = await recoverResourceImport(
      engine,
      pending,
      current,
      retryBusy: true,
    );
    if (installed == null || !current()) return;
    Json? snapshot;
    try {
      snapshot = object(await engine.call('getStorageOverview'));
    } catch (failure) {
      debugPrint(failure.toString());
    }
    if (!current() || readPendingResourceImport()?.token != pending.token)
      return;
    resourceTransferScroll = destination == 'resources' ? scrollOffset : 0;
    resourceTransferKeyboard = false;
    setState(() {
      error = '';
      storageSnapshot = snapshot ?? storageSnapshot;
      page = 'resources';
      resourceTransferOpen = true;
      resourceImportPackId = null;
      resourceImportKind = null;
      resourceImportVariant = null;
      resourceRecommendation = null;
      recoveredResourceImport = (pending: pending, installed: installed);
    });
    restoreScroll();
  }

  FocusNode get storageFallbackFocus =>
      storageRoutes.isEmpty ? storageOverviewFocus : storageBackFocus;

  FocusNode? storageFocusFor(StorageRoute route) =>
      route.page == StoragePage.overview
      ? storageOverviewFocus
      : storageReturnRoute == route
      ? storageOpenerFocus
      : null;

  void openStorage(StorageRoute route) {
    final keyboard = keyboardFocus;
    setState(() {
      storageReturnRoute = null;
      storageRoutes.add((
        route: route,
        scroll: scrollOffset,
        keyboard: keyboard,
      ));
    });
    restoreScroll(0, keyboard ? storageBackFocus : null);
    final release = objects(storageSnapshot?['entries'] ?? const []).any(
      (entry) =>
          entry['id'] == route.entry &&
          (entry['release'] != null || entry['modelRelease'] != null),
    );
    if (storageSnapshot == null ||
        route.page == StoragePage.overview ||
        release) {
      unawaited(loadStorage());
    }
  }

  Future<void> closeRemovedRelease(Json entry, bool reclaimed) async {
    final visit = storageRoutes.lastOrNull;
    final keyboard = keyboardFocus;
    await loadStorage();
    if (!mounted || visit != storageRoutes.lastOrNull) return;
    final pack = entry['release']?['packId'] as String?;
    final recommended =
        pack != null &&
        page == 'resources' &&
        storageRoutes.length == 1 &&
        objects(storageSnapshot?['recommendedPacks'] ?? const [])
            .any((item) => item['packId'] == pack);
    if (recommended) resourceRecommendation = pack;
    if (!reclaimed) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(t('resources.release_space_pending'))),
      );
    }
    closeStorage(
      returnFocus: recommended ? recommendedPackFocus : null,
      keyboard: keyboard,
    );
  }

  void closeStorage({FocusNode? returnFocus, bool keyboard = false}) {
    if (storageRoutes.isEmpty) {
      if (page == 'resources') {
        if (settingsResourceReturn case final back?) {
          settingsResourceReturn = null;
          resourceRecoveryRequest++;
          storageRequest++;
          storageRefresh?.cancel();
          restoreSettings(back, settingsResourcesFocus);
        } else {
          returnFromPortionSetup();
        }
      }
      return;
    }
    final closed = storageRoutes.last;
    setState(() {
      storageRoutes.removeLast();
      storageReturnRoute = closed.keyboard || keyboard ? closed.route : null;
    });
    restoreScroll(closed.scroll);
    scheduleStorageRefresh();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (storageReturnRoute == closed.route) {
        final opener = returnFocus ?? storageFocusFor(closed.route);
        final focus = opener?.context?.mounted == true
            ? opener!
            : storageFallbackFocus;
        final anchor = focus.context;
        if (anchor?.mounted == true) {
          unawaited(
            Scrollable.ensureVisible(
              anchor!,
              alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
            ),
          );
          focus.requestFocus();
        }
      }
      if (closed.route.page == StoragePage.rebuild && viewingStorage) {
        unawaited(loadStorage());
      }
    });
  }

  void openReviewOverview() {
    final fromSourceWithKeyboard =
        reviewState.occurrence != null &&
        keyboardFocus &&
        sourceOverviewFocus.hasFocus;
    changeReview(() {
      reviewState.overviewScroll = scrollOffset;
      reviewState.returnToSourceOverview = fromSourceWithKeyboard;
      overview = true;
      review = true;
    });
    restoreScroll();
    if (fromSourceWithKeyboard) overviewBackFocus.requestFocus();
  }

  void restoreOverviewCaller({Json? activation}) {
    final restoreSourceControl = reviewState.returnToSourceOverview;
    changeReview(() {
      applyPracticeActivation(activation);
      reviewState.returnToSourceOverview = false;
      overview = false;
      review = false;
    });
    restoreScroll(reviewState.overviewScroll);
    if (restoreSourceControl) {
      sourceOverviewFocus.requestFocus();
    } else {
      focusPractice();
    }
  }

  void exitOverview() {
    if (!review) {
      unawaited(reviewLibrary(source: libraryOverviewSource));
    } else if (reviewState.occurrence == null &&
        practiceStarted &&
        practiceFrozen) {
      unawaited(startStudy());
    } else {
      restoreOverviewCaller();
    }
  }

  Object get speechScope => (
    page,
    selection,
    overview,
    reviewState.tab,
    reviewState.portion,
    reviewState.detail,
    reviewState.occurrence,
    reviewState.nextLesson,
    personalEntry,
    mistakeDrill,
  );

  void changeReview(VoidCallback change) {
    final previous = speechScope;
    final wasStudying = studying;
    setState(change);
    if (wasStudying && !studying) clearTypingFeedback();
    if (speechScope != previous) {
      reviewState.nextLessonRequest = null;
      stopSpeech();
    }
  }

  String? summaryText(Json? result) =>
      (result?['summary'] ?? lesson?['summary'])?['text'] as String?;

  Future<void> speakOverview(String part) async {
    final selected = selection;
    final article = lesson;
    if (selected == null || article == null) return;
    final scope = speechScope;
    final text = summaryText(overviewResult);
    await playOverviewSpeech(
      selected,
      article,
      studyOverviewSpeech,
      hasRecording,
      part,
      overviewResult,
      () =>
          speechScope == scope &&
          (part != 'summary' || summaryText(overviewResult) == text),
    );
  }

  Future<void> playOverviewSpeech(
    Json selected,
    Json article,
    Json? speech,
    bool hasAudio,
    String part,
    Json? result,
    bool Function() isCurrent,
  ) async {
    final generated = result?['summary'];
    final summary = part == 'summary';
    final target = article['target'] as String;
    final text = summary
        ? ((generated ?? article['summary'])?['text'] as String?)
        : objects(article['sentences'])
              .map((line) => sentenceSpeech(line, target))
              .join('\n');
    if (text == null) return;
    final digest = summary && generated is Map
        ? generated['speechDigest'] as String?
        : null;
    final direct = summary
        ? generated is Map
              ? digest != null
              : (speech?['summary'] as bool? ?? hasAudio)
        : (speech?['passageClip'] as bool? ?? hasAudio);
    final clips = direct || summary
        ? null
        : (speech?['sentenceClips'] as List?)?.cast<int>();
    await playSpeech(
      text,
      target,
      engineAudio: direct
          ? () async => await engine.call('speakOverview', {
              'selection': selected,
              'part': part,
              if (digest != null) 'summaryDigest': digest,
            }) as String
          : null,
      sequence: clips?.map(
        (sentence) =>
            () async => await engine.call('speak', {
              'selection': selected,
              'sentence': sentence,
            }) as String,
      ),
      isCurrent: isCurrent,
      summary: summary,
    );
  }

  Widget card(
    Widget child, {
    Color? color,
    EdgeInsets? padding,
    double minHeight = 0,
  }) => Container(
    width: double.infinity,
    constraints: BoxConstraints(minHeight: minHeight),
    padding: padding ?? const EdgeInsets.all(20),
    decoration: BoxDecoration(
      color: color ?? palette.panel,
      border: Border.all(color: edge),
      borderRadius: BorderRadius.circular(14),
    ),
    child: child,
  );

  Widget label(String text, {double size = 14, Color? color}) => Text(
    text,
    style: TextStyle(fontSize: size, color: color ?? dim),
  );

  Widget title(
    String text, {
    double size = 28,
    String? semanticsLabel,
    int? maxLines,
  }) => Text(
    text,
    semanticsLabel: semanticsLabel,
    maxLines: maxLines,
    overflow: maxLines == null ? null : TextOverflow.ellipsis,
    style: TextStyle(fontSize: size, fontWeight: FontWeight.w700),
  );

  Widget action(
    String text,
    VoidCallback? callback, {
    bool highlighted = false,
    bool primary = false,
    FocusNode? focusNode,
    String? semanticsLabel,
  }) => OutlinedButton(
    style: OutlinedButton.styleFrom(
      minimumSize: const Size(0, 44),
      foregroundColor: primary
          ? StudyPalette.onAction
          : highlighted
          ? accent
          : ink,
      backgroundColor: primary
          ? palette.action
          : highlighted
          ? tint
          : palette.panel,
      side: BorderSide(color: highlighted ? tint : edge),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
    ),
    focusNode: focusNode,
    onPressed: callback,
    child: Text(text, semanticsLabel: semanticsLabel),
  );

  String passageSpeechKey(Json? article) =>
      article?['workId'] is String ? 'a11y.read_portion' : 'a11y.read_article';

  Widget speaker({bool word = false, String? part}) {
    final name = t(
      part == 'summary'
          ? 'a11y.read_summary'
          : part == 'passage'
          ? passageSpeechKey(lesson)
          : word
          ? 'a11y.read_current_word'
          : 'a11y.read_current_sentence',
    );
    final tooltip = part == null
        ? '$name (${shortcutLabel(word ? 'speakWord' : 'speakSentence')})'
        : name;
    return SpeakerButton(
      label: name,
      tooltip: tooltip,
      color: accent,
      onPressed: () => part == null ? speak(word: word) : speakOverview(part),
    );
  }

  Widget source(
    String id, {
    String? external,
    String? caption,
    bool useRegistry = true,
  }) {
    final imported = const {
      'local-text': 'import.article.paste_text',
      'local-file': 'import.article.local_file',
      'local-url': 'import.article.url',
      'local-feed': 'settings.news_sources',
    }[id];
    final entry = useRegistry ? sources[id] : null;
    final data = entry == null ? null : object(entry);
    final registeredName = data?['name'] as String?;
    final name = caption ?? (imported == null ? registeredName : t(imported));
    if (name == null || name.isEmpty) return const SizedBox.shrink();
    final url = external?.startsWith('https://') == true
        ? external
        : data?['url'] as String?;
    if (url == null || !url.startsWith('https://'))
      return label(name, size: 12);
    return InkWell(
      onTap: () => web.window.open(url, '_blank', 'noopener,noreferrer'),
      child: Text(name, style: TextStyle(fontSize: 12, color: accent)),
    );
  }

  Widget articleAttribution(Json article) => source(
    article['source'] as String,
    external: article['sourceUrl'] as String?,
    caption: article['feed']?['sourceName'] as String?,
  );

  Widget select({
    required String name,
    required String value,
    required List<DropdownMenuItem<String>> options,
    required ValueChanged<String?>? onChanged,
    bool expanded = false,
    bool inline = false,
    FocusNode? focusNode,
  }) {
    final control = DecoratedBox(
      decoration: BoxDecoration(
        color: palette.panel,
        border: Border.all(color: edge),
        borderRadius: BorderRadius.circular(9),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: DropdownButtonHideUnderline(
          child: DropdownButton<String>(
            value: value,
            items: options,
            onChanged: onChanged,
            isExpanded: expanded,
            focusNode: focusNode,
          ),
        ),
      ),
    );
    if (inline) {
      return Row(
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        children: [
          Flexible(child: label(name)),
          const SizedBox(width: 12),
          control,
        ],
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [label(name), const SizedBox(height: 5), control],
    );
  }

  Widget backButton(
    VoidCallback? onPressed, {
    String key = 'common.back',
    FocusNode? focusNode,
  }) => IconButton(
    tooltip: t(key),
    color: accent,
    focusNode: focusNode,
    onPressed: onPressed,
    icon: const Icon(Icons.arrow_back),
  );

  Widget discoveryControls({required bool focusSearch}) => Builder(
    builder: (context) {
      if (reopenDiscoverFilter case final double offset) {
        reopenDiscoverFilter = null;
        final target = preferences.target;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (context.mounted &&
              page == 'discover' &&
              preferences.target == target) {
            unawaited(chooseDiscoverySource(context, returnScroll: offset));
          }
        });
      }
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          LayoutBuilder(
            builder: (context, constraints) => Wrap(
              spacing: 14,
              runSpacing: 10,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                SizedBox(
                  width: constraints.maxWidth >= 910
                      ? constraints.maxWidth * .44
                      : constraints.maxWidth,
                  child: TextField(
                    controller: discoverSearch,
                    focusNode: focusSearch ? libraryArticleCallerFocus : null,
                    onChanged: (_) => setState(clearHiddenDiscoverPreview),
                    onSubmitted: submitDiscoverSearch,
                    textInputAction: TextInputAction.search,
                    decoration: InputDecoration(
                      labelText: t('discover.search_or_url'),
                      prefixIcon: const Icon(Icons.search),
                      filled: true,
                      fillColor: palette.panel,
                      contentPadding: const EdgeInsets.symmetric(vertical: 12),
                      border: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(10),
                        borderSide: BorderSide(color: edge),
                      ),
                      enabledBorder: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(10),
                        borderSide: BorderSide(color: edge),
                      ),
                    ),
                  ),
                ),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    LanguagePickerField(
                      t: t,
                      languageName: language,
                      value: preferences.target,
                      choices: learningLanguages,
                      onChanged: changeTarget,
                      highlighted: true,
                      showLabel: false,
                    ),
                    action(
                      discoverSourceName(discoverSource),
                      () => chooseDiscoverySource(context),
                      highlighted: discoverSource.isNotEmpty,
                      focusNode: discoverFilterFocus,
                    ),
                    action(
                      t('import.article.import_text'),
                      () => openArticleImport(
                        discoverImportSource(_LibraryArticleAction.importText),
                      ),
                      primary: true,
                      focusNode: libraryArticleFocusFor(
                        discoverImportSource(_LibraryArticleAction.importText),
                      ),
                    ),
                    if (library?['canImportUrl'] == true &&
                        visibleFeeds.isNotEmpty)
                      action(
                        t(
                          refreshingDiscovery
                              ? 'discover.refreshing'
                              : 'discover.refresh',
                        ),
                        refreshingDiscovery ? null : refreshDiscovery,
                      ),
                  ],
                ),
              ],
            ),
          ),
          if (failedFeeds != 0)
            Semantics(
              liveRegion: true,
              child: label(
                t('discover.refresh_failed', {'count': failedFeeds}),
              ),
            ),
        ],
      );
    },
  );

  Set<String> availableDiscoverySources(String target) => {
    '',
    for (final item in [
      ...objects(library!['lessons']),
      ...objects(library!['works'] ?? []),
    ])
      if (item['target'] == target && item['historical'] != true)
        _discoverFilterKey(discoverLessonSource(item)),
    for (final item in discoverFeeds)
      if (item['lang'] == target && item['enabled'] == true)
        item['id'] as String,
    for (final item in removedArticleCopies)
      if (item['target'] == target)
        _discoverFilterKey(discoverLessonSource(item)),
  };

  void updateDiscoverSourceChoices(String target) {
    discoverSourceChoices.value = {
      for (final id in availableDiscoverySources(target))
        id: discoverSourceName(id),
    };
  }

  Future<void> chooseDiscoverySource(
    BuildContext context, {
    double? returnScroll,
  }) async {
    if (discoverSourceDialogOpen) return;
    final target = preferences.target;
    discoverSourceDialogOpen = true;
    updateDiscoverSourceChoices(target);
    DiscoverySourceChoice? picked;
    try {
      picked = await showDialog<DiscoverySourceChoice>(
        context: context,
        barrierColor: palette.scrim,
        builder: (dialog) => DiscoverSourceDialog(
          t: t,
          sources: discoverSourceChoices,
          selected: discoverSource,
          returnScroll: returnScroll,
        ),
      );
    } finally {
      discoverSourceDialogOpen = false;
    }
    if (!mounted || page != 'discover' || preferences.target != target) return;
    if (picked?.manageScroll case final double offset) {
      openFeedSettings(sourceListScroll: offset);
      return;
    }
    if (picked?.source case final String source
        when availableDiscoverySources(target).contains(source)) {
      setState(() {
        discoverSource = source;
        clearHiddenDiscoverPreview();
      });
    }
    discoverFilterFocus.requestFocus();
  }

  void openFeedSettings({double? sourceListScroll}) {
    stopDiscoverSpeech();
    feedReturn = page;
    feedScroll = scrollOffset;
    feedSourceListScroll = sourceListScroll;
    setState(() => page = 'feed-settings');
    restoreScroll();
  }

  Future<void> closeFeedSettings() async {
    final destination = feedReturn;
    final offset = feedScroll;
    final sourceListScroll = feedSourceListScroll;
    setState(() {
      page = destination;
      if (destination == 'discover') {
        reopenDiscoverFilter = sourceListScroll ?? 0;
      }
    });
    restoreScroll(offset, destination == 'settings' ? feedSettingsFocus : null);
    if (destination == 'discover') await loadDiscovery();
  }

  Widget discoverCard(
    BuildContext context,
    _DiscoverKind kind,
    Json item,
    bool previews,
  ) {
    final selected = previews && discoverPreview?.includes(kind, item) == true;
    final editable =
        kind == _DiscoverKind.lesson &&
        const {'local-text', 'local-file'}.contains(item['source']);
    final manageable =
        kind == _DiscoverKind.lesson &&
        library?['removedArticleCopies'] != null &&
        const {'local-url', 'local-feed'}.contains(item['source']);
    final name = item['title'] as String;
    final shape = RoundedRectangleBorder(
      side: BorderSide(color: edge),
      borderRadius: BorderRadius.circular(14),
    );
    final feed = item['feed'];
    final author = item['author'] as String? ?? '';
    final source = kind == _DiscoverKind.feed
        ? ''
        : feed?['sourceName'] as String? ??
              discoverSourceName(discoverLessonSource(item));
    final authorPrefix = '$author, ';
    final sourceLabel =
        feed == null &&
            sources.containsKey(item['source']) &&
            author.isNotEmpty &&
            source.startsWith(authorPrefix)
        ? source.substring(authorPrefix.length)
        : source;
    final opening = kind == _DiscoverKind.feed
        ? null
        : discoverDetailsFor(kind, item)?['opening'] as String?;
    final returnSource = libraryArticleSource(kind, item);
    final editSource = libraryArticleSource(
      kind,
      item,
      action: _LibraryArticleAction.edit,
    );
    final VoidCallback? activate = previews
        ? () => selectDiscoverPreview(kind, item)
        : switch (kind) {
            _DiscoverKind.lesson => () => open(item, source: returnSource),
            _DiscoverKind.work => () => openWork(item, returnSource),
            _DiscoverKind.feed => openDiscoverFeed(item, returnSource),
          };
    final content = Stack(
      children: [
        MergeSemantics(
          child: Semantics(
            button: true,
            enabled: activate != null,
            selected: previews ? selected : null,
            label: t(
              previews
                  ? 'discover.preview_article'
                  : 'discover.open_article_named',
              {'title': name},
            ),
            child: InkWell(
              onTap: activate,
              focusNode: libraryArticleFocusFor(
                returnSource,
                alternate: !selected,
              ),
              customBorder: shape,
              child: Padding(
                padding: EdgeInsets.fromLTRB(16, 15, editable ? 58 : 16, 15),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          ExcludeSemantics(child: title(name, size: 17)),
                          const SizedBox(height: 5),
                          if (kind == _DiscoverKind.feed)
                            feedMetadata(item)
                          else
                            discoverMetadata(
                              [
                                author,
                                sourceLabel,
                                t('portion.total_sentences', {
                                  'count': item['sentenceCount'] as int,
                                }),
                                ...discoverLength(kind, item),
                                if (publicationDate(feed?['publishedAt'])
                                    case final String date)
                                  date,
                              ],
                              level:
                                  (feed?['difficulty'] ?? item['level'])
                                      as String?,
                            ),
                          if (opening != null && opening.isNotEmpty) ...[
                            const SizedBox(height: 8),
                            Text(
                              opening,
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(fontSize: 14, color: ink),
                            ),
                          ],
                        ],
                      ),
                    ),
                    const SizedBox(width: 8),
                    Icon(
                      Icons.chevron_right,
                      size: 20,
                      color: activate == null ? dim : accent,
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
        if (editable)
          Positioned(
            right: 6,
            top: 4,
            child: IconButton(
              tooltip: t('import.article.edit'),
              icon: const Icon(Icons.edit_outlined),
              focusNode: libraryArticleFocusFor(editSource),
              onPressed: () => editLocalArticle(item, editSource),
            ),
          ),
      ],
    );
    return Material(
      color: selected ? tint : palette.panel,
      shape: shape,
      clipBehavior: Clip.antiAlias,
      child: manageable
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                content,
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
                  child: action(
                    t('discover.offline.manage'),
                    () => manageOfflineCopy(context, item),
                    semanticsLabel: t('discover.offline.manage_named', {
                      'title': name,
                    }),
                    focusNode: offlineFocusArticle == item['id']
                        ? offlineCopyFocus
                        : null,
                  ),
                ),
              ],
            )
          : content,
    );
  }

  Widget discoverCards(List<(_DiscoverKind?, Json)> entries, bool previews) =>
      LayoutBuilder(
        builder: (context, constraints) {
          const gap = 12.0;
          final columns = previews
              ? ((constraints.maxWidth + gap) / (220 + gap)).floor().clamp(1, 3)
              : 1;
          Widget buildCard((_DiscoverKind?, Json) entry) {
            final (kind, item) = entry;
            return KeyedSubtree(
              key: ValueKey((
                kind,
                item['id'] ?? item['itemId'] ?? item['articleId'],
                item['revision'],
              )),
              child: kind == null
                  ? removedCopyCard(item)
                  : discoverCard(context, kind, item, previews),
            );
          }

          if (columns == 1) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (var i = 0; i < entries.length; i++) ...[
                  if (i > 0) const SizedBox(height: gap),
                  buildCard(entries[i]),
                ],
              ],
            );
          }
          final rows = <Widget>[];
          for (var start = 0; start < entries.length; start += columns) {
            final slice = entries.sublist(
              start,
              start + columns > entries.length
                  ? entries.length
                  : start + columns,
            );
            if (start > 0) rows.add(const SizedBox(height: gap));
            rows.add(
              IntrinsicHeight(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (var col = 0; col < columns; col++) ...[
                      if (col > 0) const SizedBox(width: gap),
                      Expanded(
                        child: col < slice.length
                            ? buildCard(slice[col])
                            : const SizedBox.shrink(),
                      ),
                    ],
                  ],
                ),
              ),
            );
          }
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: rows,
          );
        },
      );

  Widget discoverPreviewPane(_DiscoverPreview preview, Json item) {
    final data = preview.data;
    final summary = data?['summary'] as Map?;
    final summaryText = summary?['text'] as String?;
    final isFeed = preview.kind == _DiscoverKind.feed;
    final count = (data?['sentenceCount'] ?? item['sentenceCount']) as int?;
    final author = item['author'] as String?;
    final feed = item['feed'];
    final resume = !isFeed && resumablePortionFor(item) != null;
    final returnSource = libraryArticleSource(
      preview.kind,
      item,
      inPreview: true,
    );
    final openSelected = switch (preview.kind) {
      _DiscoverKind.lesson => () => open(item, source: returnSource),
      _DiscoverKind.work => () => openWork(item, returnSource),
      _DiscoverKind.feed => openDiscoverFeed(item, returnSource),
    };
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(item['title'] as String, size: 22),
          const SizedBox(height: 8),
          if (isFeed)
            feedMetadata(item)
          else
            discoverMetadata([
              if (author != null) author,
              feed?['sourceName'] as String? ??
                  discoverSourceName(discoverLessonSource(item)),
              if (publicationDate(feed?['publishedAt']) case final String date)
                date,
              if (count != null) t('portion.total_sentences', {'count': count}),
              ...discoverLength(
                preview.kind,
                item,
                characters: data?['characters'] as int?,
              ),
            ], level: (feed?['difficulty'] ?? item['level']) as String?),
          if (!isFeed && data == null) ...[
            const SizedBox(height: 14),
            Semantics(
              liveRegion: true,
              child: label(
                t(
                  preview.failed
                      ? 'discover.preview_unavailable'
                      : 'draft.loading',
                ),
              ),
            ),
          ],
          if (data?['opening'] case final List opening
              when opening.isNotEmpty) ...[
            const SizedBox(height: 16),
            label(
              opening.cast<String>().join(preview.target == 'ja' ? '' : ' '),
              size: 17,
              color: ink,
            ),
          ],
          if (summary != null &&
              summaryText != null &&
              preferences.enabled('summary')) ...[
            const SizedBox(height: 16),
            card(
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: title(t('practice.summary.label'), size: 16),
                      ),
                      if (summaryText.trim().isNotEmpty &&
                          (data?['summaryAudio'] == true ||
                              localSpeech.available(preview.target)))
                        SpeakerButton(
                          label: t('a11y.read_summary'),
                          color: accent,
                          onPressed: () => unawaited(
                            speakDiscoverSummary(preview, summaryText),
                          ),
                        ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  label(summaryText, color: ink),
                  for (final tag in preferences.references(
                    preview.target,
                    supported(preview.target),
                  ))
                    if (summary['translations']?[tag] case final String text)
                      Padding(
                        padding: const EdgeInsets.only(top: 7),
                        child: label(text),
                      ),
                ],
              ),
              padding: const EdgeInsets.all(14),
            ),
          ],
          const SizedBox(height: 18),
          action(
            t(
              resume
                  ? 'practice.continue_practice'
                  : switch (preview.kind) {
                      _DiscoverKind.lesson => 'practice.begin',
                      _DiscoverKind.work => 'portion.choose',
                      _DiscoverKind.feed => 'discover.open_article',
                    },
            ),
            openSelected,
            primary: true,
            focusNode: libraryArticleFocusFor(returnSource),
          ),
        ],
      ),
    );
  }

  Widget discoverPage(bool previews) {
    final available = objects(library!['lessons']);
    bool matchesLocal(Json item) =>
        item['target'] == preferences.target &&
        item['historical'] != true &&
        matchesDiscovery(
          item['title'] as String,
          item['author'] as String,
          discoverLessonSource(item),
          sourceName: item['feed']?['sourceName'] as String?,
          urls: item['sourceUrls'] ?? item['sourceUrl'],
        );
    final lessons = available.where(matchesLocal).toList();
    final works = objects(library!['works'] ?? []).where(matchesLocal).toList();
    final savedItems = {
      for (final item in [...available, ...removedArticleCopies])
        if (item['feed']?['itemId'] case final String id) id,
    };
    final news = discoveryLanguage == preferences.target
        ? discoverArticles
              .where(
                (item) =>
                    !savedItems.contains(item['itemId']) &&
                    matchesDiscovery(
                      item['title'] as String,
                      '',
                      item['sourceId'] as String,
                      urls: item['url'],
                    ),
              )
              .toList()
        : <Json>[];
    final current = previews ? discoverPreview : null;
    final selectedItem = current == null || current.target != preferences.target
        ? null
        : switch (current.kind) {
            _DiscoverKind.lesson => lessons,
            _DiscoverKind.work => works,
            _DiscoverKind.feed => news,
          }.where((item) => current.includes(current.kind, item)).firstOrNull;
    updateVisibleDiscoverPreview(selectedItem == null ? null : current);
    final removed = removedArticleCopies.where(matchesLocal).toList();
    final saved = <(_DiscoverKind?, Json)>[
      for (final item in lessons) (_DiscoverKind.lesson, item),
      for (final item in removed)
        if (item['importOrder'] != null) (null, item),
    ].indexed.toList();
    // Keep the pack and import ordering while an offline copy is absent.
    int order(Json item) => item['importOrder'] as int? ?? 9007199254740991;
    saved.sort((first, second) {
      final byImport = order(second.$2.$2).compareTo(order(first.$2.$2));
      return byImport != 0 ? byImport : first.$1.compareTo(second.$1);
    });
    final articles = <(_DiscoverKind?, Json)>[
      for (final (_, entry) in saved) entry,
      for (final item in news) (_DiscoverKind.feed, item),
      for (final item in removed)
        if (item['importOrder'] == null) (null, item),
    ];
    final caller = libraryArticleCaller;
    final focusSearch =
        caller != null &&
        caller.page == 'discover' &&
        (caller.action == _LibraryArticleAction.search ||
            caller.kind != null &&
                ![
                  ...articles,
                  for (final item in works) (_DiscoverKind.work, item),
                ].any((entry) {
                  final (kind, item) = entry;
                  if (kind == null || kind != caller.kind) return false;
                  final source = libraryArticleSource(kind, item);
                  return source.id == caller.id &&
                      source.revision == caller.revision;
                }));
    final listing = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (articles.isEmpty && works.isEmpty) label(t('discover.empty')),
        if (articles.isNotEmpty) discoverCards(articles, previews),
        if (works.isNotEmpty) ...[
          if (articles.isNotEmpty) const SizedBox(height: 18),
          title(t('portion.long_works'), size: 16),
          const SizedBox(height: 10),
          discoverCards([
            for (final item in works) (_DiscoverKind.work, item),
          ], previews),
        ],
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(t('practice.discover_articles')),
        const SizedBox(height: 18),
        discoveryControls(focusSearch: focusSearch),
        const SizedBox(height: 18),
        if (previews)
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  flex: 5,
                  child: SingleChildScrollView(
                    controller: scroll,
                    child: listing,
                  ),
                ),
                if (selectedItem != null && current != null) ...[
                  const SizedBox(width: 18),
                  Expanded(
                    flex: 6,
                    child: SingleChildScrollView(
                      primary: false,
                      key: PageStorageKey(current),
                      child: discoverPreviewPane(current, selectedItem),
                    ),
                  ),
                ],
              ],
            ),
          )
        else
          listing,
      ],
    );
  }

  Widget lessonList(bool compact) {
    final lessons = objects(library!['lessons'])
        .where((item) => item['target'] == preferences.target)
        .toList();
    final availableWorks = objects(library!['works'] ?? [])
        .where((item) => item['target'] == preferences.target)
        .toList();
    final works = availableWorks.where((item) => item['historical'] != true);
    final portionSources = [...availableWorks, ...lessons];
    final savedPortions = [
      for (final portion in resumablePortions)
        if (portionSources
                .where(
                  (work) =>
                      work['id'] == portion['workId'] &&
                      work['revision'] == portion['revision'],
                )
                .firstOrNull
            case final Json work)
          (portion, work),
    ];
    final groups = [
      (
        'practice.continue_study',
        lessons.where(
          (item) =>
              hasStartedPractice(object(item['checkpoint'])) &&
              item['checkpoint']['complete'] == false,
        ),
      ),
      (
        'practice.studied_articles',
        lessons.where((item) => item['checkpoint']['complete'] == true),
      ),
      (
        'draft.available_passages',
        lessons.where(
          (item) =>
              !hasStartedPractice(object(item['checkpoint'])) &&
              item['checkpoint']['complete'] == false &&
              resumablePortionFor(item) == null,
        ),
      ),
    ];
    final listing = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final (name, items) in groups.where(
          (group) =>
              group.$2.isNotEmpty ||
              group.$1 == 'practice.continue_study' && savedPortions.isNotEmpty,
        )) ...[
          title(t(name), size: 16),
          const SizedBox(height: 10),
          card(
            Column(
              children: [
                for (final item in items) ...[
                  if (item != items.first) Divider(color: edge),
                  lessonRow(item),
                ],
                if (name == 'practice.continue_study')
                  for (final (index, (entry, work))
                      in savedPortions.indexed) ...[
                    if (items.isNotEmpty || index > 0) Divider(color: edge),
                    savedPortionRow(entry, work),
                  ],
              ],
            ),
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
          ),
          const SizedBox(height: 20),
        ],
        completedPortionList(portionSources),
        recentPractice(),
        earlierPractice(),
        if (works.isNotEmpty) ...[
          title(t('portion.long_works'), size: 16),
          const SizedBox(height: 10),
          card(
            Column(
              children: [
                for (final item in works) ...[
                  if (item != works.first) Divider(color: edge),
                  workRow(item),
                ],
              ],
            ),
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
          ),
          const SizedBox(height: 20),
        ],
        action(t('practice.discover_articles'), () => navigate('discover')),
      ],
    );
    final picker = LanguagePickerField(
      t: t,
      languageName: language,
      value: preferences.target,
      choices: learningLanguages,
      onChanged: changeTarget,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (compact) ...[
          title(t('practice.library_title')),
          const SizedBox(height: 10),
          picker,
        ] else
          Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [title(t('practice.library_title')), picker],
          ),
        const SizedBox(height: 24),
        action(
          t('mistakes.title'),
          () => openMistakes(libraryMistakesFocus),
          focusNode: libraryMistakesFocus,
        ),
        const SizedBox(height: 16),
        listing,
      ],
    );
  }

  Widget workRow(Json item) {
    final resume = resumablePortionFor(item) != null;
    final returnSource = libraryArticleSource(_DiscoverKind.work, item);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 9),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                title(item['title'] as String, size: 17),
                label(
                  '${item['author']} \u00b7 ${t('portion.total_sentences', {'count': item['sentenceCount'] as int})}',
                  size: 13,
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
          Semantics(
            button: true,
            label: t(resume ? 'portion.resume_work' : 'portion.open_work', {
              'title': item['title'] as String,
            }),
            child: action(
              t(resume ? 'practice.continue_practice' : 'portion.choose'),
              () => openWork(item, returnSource),
              focusNode: libraryArticleFocusFor(returnSource),
            ),
          ),
        ],
      ),
    );
  }

  Widget lessonRow(Json item) {
    final state = object(item['checkpoint']);
    final finished = state['complete'] == true;
    final resume = hasStartedPractice(state) && !finished;
    final name = item['title'] as String;
    final earlier = item['historical'] == true
        ? t('import.article.earlier_revision', {
            'revision': item['revision'] as int,
          })
        : null;
    final actionLabel = t(
      resume
          ? 'practice.continue_practice'
          : finished
          ? 'review.open'
          : item['hasPortions'] == true
          ? 'portion.choose'
          : 'review.open_article_overview',
    );
    final returnSource = libraryArticleSource(_DiscoverKind.lesson, item);
    final editSource = libraryArticleSource(
      _DiscoverKind.lesson,
      item,
      action: _LibraryArticleAction.edit,
    );
    final editable =
        item['historical'] != true &&
        const {'local-text', 'local-file'}.contains(item['source']);
    final details = <String?>[
      resume
          ? t('draft.sentence_counter', {
              'current': (state['sentence'] as int) + 1,
              'total': item['sentenceCount'] as int,
            })
          : item['author'] as String,
      if (finished) completionDate(item['id'], item['revision']),
      earlier,
    ].whereType<String>().where((value) => value.isNotEmpty).join(' · ');
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 9),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                title(name, size: 17),
                if (details.isNotEmpty) ...[
                  const SizedBox(height: 5),
                  label(details, size: 13),
                ],
              ],
            ),
          ),
          const SizedBox(width: 8),
          if (editable) ...[
            IconButton(
              tooltip: t('import.article.edit'),
              icon: const Icon(Icons.edit_outlined),
              focusNode: libraryArticleFocusFor(editSource),
              onPressed: () => editLocalArticle(item, editSource),
            ),
            const SizedBox(width: 8),
          ],
          action(
            actionLabel,
            () => open(item, source: returnSource),
            primary: resume,
            semanticsLabel: [actionLabel, name, ?earlier].join(', '),
            focusNode:
                finished &&
                    libraryReviewFocusId ==
                        (
                          lessonId: item['id'],
                          revision: item['revision'],
                          portion: false,
                        )
                ? libraryReviewRowFocus
                : libraryArticleFocusFor(returnSource),
          ),
        ],
      ),
    );
  }

  Widget portionPreview(BuildContext context, bool compact) {
    final preview = portion;
    final data = preview?.data;
    final header = Row(
      children: [
        backButton(closePortion, focusNode: portionBackFocus),
        Expanded(child: title(t('portion.choose'))),
      ],
    );
    if (data == null) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          header,
          if (preview?.loading == true) label(t('draft.loading')),
        ],
      );
    }

    final loading = preview!.loading;
    final work = object(data['work']);
    final workLanguage = work['target'] as String;
    final references = preferences.references(
      workLanguage,
      supported(workLanguage),
    );
    final bilingual = preview.bilingual;
    final range = object(data['range']);
    final start = range['start'] as int;
    final end = range['end'] as int;
    final total = work['sentenceCount'] as int;
    final lines = objects(data['sentences']);
    final needsTranslation =
        bilingual != null &&
        lines.any(
          (line) =>
              preview.versions[bilingual]?[line['index']]?['state'] ==
              'unavailable',
        );
    final first = lines.firstOrNull?['index'] as int? ?? 0;
    final after = (lines.lastOrNull?['index'] as int? ?? -1) + 1;
    final covered = data['coveredSentences'] as int;
    final typed = data['typedSentences'] as int?;
    final unknown = data['unknownCoveredSentences'] as int? ?? 0;
    final coverage = typed != null && typed != covered
        ? t('portion.coverage_detail', {
            'typed': typed,
            'covered': covered,
            'total': total,
          })
        : t('portion.covered_sentences', {'count': covered, 'total': total});
    final chapters = objects(data['chapters'] ?? [])
        .where((chapter) => chapter['title'] != null)
        .toList();
    final visibleChapter = chapters
        .where((chapter) => (chapter['start'] as int) <= first)
        .lastOrNull;
    final targetUnit = data['targetUnit'] as String;
    final estimate = data['estimate'];
    void plan({int? target, bool? preferOver}) => unawaited(
      refreshPortion({
        'targetQuantity': target ?? data['targetQuantity'],
        'targetUnit': targetUnit,
        'preferOver': preferOver ?? data['preferOver'],
      }),
    );
    void applyTarget() {
      final parsed = int.tryParse(portionTarget.text);
      if (parsed == null) {
        portionTarget.text = '${data['targetQuantity']}';
        return;
      }
      plan(target: parsed.clamp(1, 10000));
    }

    Widget boundary(String key, bool earlier, bool later) => Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        title(t('portion.$key'), size: 14),
        const SizedBox(width: 6),
        IconButton.outlined(
          tooltip: t('portion.${key}_earlier'),
          onPressed: !loading && earlier ? () => adjustPortion(key, -1) : null,
          icon: const Icon(Icons.remove),
        ),
        const SizedBox(width: 4),
        IconButton.outlined(
          tooltip: t('portion.${key}_later'),
          onPressed: !loading && later ? () => adjustPortion(key, 1) : null,
          icon: const Icon(Icons.add),
        ),
      ],
    );
    final rangeStatus = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 12,
          runSpacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            if (start < end) ...[
              title(portionRangeLabel(start, end), size: 15),
              label(studyAmount(t, targetUnit, data[targetUnit] as int)),
              if (estimate != null) label(estimateText(t, object(estimate))),
            ] else
              title(t('portion.work_complete'), size: 15),
            label(coverage),
            if (unknown > 0)
              label(t('portion.coverage_unknown', {'count': unknown})),
          ],
        ),
        if (preview.progressRefreshed)
          Semantics(
            liveRegion: true,
            child: label(t('portion.progress_refreshed')),
          ),
      ],
    );
    final canBegin = !loading && start < end && data['finished'] != true;
    final footerActions = Wrap(
      spacing: 8,
      runSpacing: 6,
      children: [
        action(
          t('portion.restore_suggestion'),
          loading || start >= end ? null : restoreSuggestedBoundary,
        ),
        action(
          t(
            data['resume'] == true
                ? 'practice.continue_practice'
                : 'portion.begin_study',
          ),
          canBegin ? beginPortion : null,
          primary: canBegin,
          focusNode: portionBeginFocus,
        ),
      ],
    );
    final workHeading = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(work['title'] as String, size: 24),
        const SizedBox(height: 4),
        Wrap(
          spacing: 8,
          children: [label(work['author'] as String), articleAttribution(work)],
        ),
      ],
    );
    final languageControls = references.isNotEmpty
        ? Wrap(
            spacing: 8,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            alignment: compact ? WrapAlignment.start : WrapAlignment.end,
            children: [
              DecoratedBox(
                decoration: BoxDecoration(
                  color: palette.panel,
                  border: Border.all(color: edge),
                  borderRadius: BorderRadius.circular(11),
                ),
                child: Padding(
                  padding: const EdgeInsets.all(4),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (final (showTranslations, selected) in [
                        (false, bilingual == null),
                        (true, bilingual != null),
                      ])
                        Semantics(
                          selected: selected,
                          child: TextButton(
                            focusNode: showTranslations
                                ? portionBilingualFocus
                                : null,
                            style: TextButton.styleFrom(
                              minimumSize: const Size(0, 44),
                              visualDensity: VisualDensity.standard,
                              foregroundColor: selected ? accent : dim,
                              backgroundColor: selected ? tint : null,
                              shape: RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(8),
                              ),
                            ),
                            onPressed: loading
                                ? null
                                : () => setPortionReference(
                                    preview,
                                    showTranslations
                                        ? bilingual ?? references.first
                                        : null,
                                  ),
                            child: Text(
                              t(
                                showTranslations
                                    ? 'portion.bilingual'
                                    : 'portion.single_language',
                              ),
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
              if (bilingual != null)
                OutlinedButton.icon(
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    backgroundColor: palette.panel,
                    side: BorderSide(color: edge),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(9),
                    ),
                  ),
                  onPressed: loading
                      ? null
                      : () => choosePortionReference(
                          context,
                          preview,
                          references,
                        ),
                  icon: const Icon(Icons.expand_more, size: 18),
                  iconAlignment: IconAlignment.end,
                  label: Text(
                    language(bilingual),
                    semanticsLabel: t('portion.choose_translation_language'),
                  ),
                ),
              if (needsTranslation)
                action(
                  t('portion.translation_resources'),
                  loading
                      ? null
                      : () => openPortionSetup(preview, resources: true),
                ),
            ],
          )
        : action(
            t('portion.configure_references'),
            loading ? null : () => openPortionSetup(preview, resources: false),
            focusNode: portionReferencesFocus,
          );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        header,
        const SizedBox(height: 12),
        if (compact) ...[
          workHeading,
          const SizedBox(height: 8),
          languageControls,
        ] else
          Row(
            children: [
              Expanded(child: workHeading),
              const SizedBox(width: 16),
              Flexible(
                child: Align(
                  alignment: Alignment.centerRight,
                  child: languageControls,
                ),
              ),
            ],
          ),
        const SizedBox(height: 12),
        Wrap(
          spacing: 10,
          runSpacing: 8,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            SizedBox(
              width: 140,
              child: TextField(
                controller: portionTarget,
                enabled: !loading,
                keyboardType: TextInputType.number,
                inputFormatters: [FilteringTextInputFormatter.digitsOnly],
                maxLength: 5,
                textInputAction: TextInputAction.done,
                onSubmitted: (_) => applyTarget(),
                decoration: InputDecoration(
                  isDense: true,
                  labelText: t('portion.target_$targetUnit'),
                  border: const OutlineInputBorder(),
                  counterText: '',
                ),
              ),
            ),
            action(t('portion.apply_target'), loading ? null : applyTarget),
            MergeSemantics(
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(t('settings.daily.prefer_over_target')),
                  Switch(
                    value: data['preferOver'] == true,
                    onChanged: loading
                        ? null
                        : (value) => plan(preferOver: value),
                  ),
                ],
              ),
            ),
            if (chapters.length > 1)
              select(
                name: t('portion.chapter'),
                value: '${visibleChapter?['start'] ?? chapters.first['start']}',
                focusNode: portionChapterFocus,
                options: [
                  for (final chapter in chapters)
                    DropdownMenuItem(
                      value: '${chapter['start']}',
                      child: Text(chapter['title'] as String),
                    ),
                ],
                onChanged: loading
                    ? null
                    : (value) {
                        if (value != null)
                          unawaited(
                            changePortionWindow(
                              int.parse(value),
                              portionChapterFocus,
                            ),
                          );
                      },
              ),
          ],
        ),
        const SizedBox(height: 12),
        if (!compact && bilingual != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 0, 14, 6),
            child: Row(
              children: [
                Expanded(child: label(language(workLanguage), size: 14)),
                const SizedBox(width: 36),
                Expanded(child: label(language(bilingual), size: 14)),
              ],
            ),
          ),
        card(
          PortionSheet(
            key: ObjectKey(preview),
            controller: portionScroll,
            lines: lines,
            range: (start: start, end: end),
            total: total,
            loading: loading,
            compact: compact,
            translate: t,
            onStep: adjustPortion,
            onDrag: dragPortion,
            onSelect: selectPortionSentence,
            onInteraction: markPortionEdited,
            windowShift: preview.windowShift,
            onScrollWindow: (first, showsAnchor) =>
                scrollPortionWindow(preview, first, showsAnchor),
            translations: bilingual == null
                ? null
                : preview.versions[bilingual] ?? const {},
            onVisible: bilingual == null
                ? null
                : (indexes) => reportPortionViewport(preview, indexes),
            outerScroll: scroll,
            initialAnchor: preview.initialAnchor,
          ),
          padding: const EdgeInsets.symmetric(vertical: 8),
          color: palette.panel,
        ),
        const SizedBox(height: 8),
        Wrap(
          spacing: 12,
          runSpacing: 5,
          children: [
            if (start < end) ...[
              boundary('start', start > 0, start + 1 < end),
              boundary('end', end > start + 1, end < total),
            ],
            if (lines.isNotEmpty &&
                (start >= end || first >= end || after <= start))
              action(
                t('portion.select_window_start'),
                loading ? null : () => selectPortionSentence(first),
              ),
          ],
        ),
        const SizedBox(height: 8),
        card(
          compact
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    rangeStatus,
                    const SizedBox(height: 5),
                    footerActions,
                  ],
                )
              : Row(
                  children: [
                    Expanded(child: rangeStatus),
                    footerActions,
                  ],
                ),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          color: palette.panel,
        ),
        const SizedBox(height: 8),
        Wrap(
          spacing: 8,
          runSpacing: 6,
          children: [
            action(
              t('portion.previous_sentences'),
              loading || first == 0
                  ? null
                  : () => unawaited(
                      changePortionWindow(
                        (first - lines.length).clamp(0, first),
                        portionEarlierFocus,
                      ),
                    ),
              focusNode: portionEarlierFocus,
            ),
            action(
              t('portion.next_sentences'),
              loading || after >= total
                  ? null
                  : () => unawaited(
                      changePortionWindow(after, portionLaterFocus),
                    ),
              focusNode: portionLaterFocus,
            ),
          ],
        ),
      ],
    );
  }

  Widget split(
    bool compact,
    List<Widget> children, {
    bool equalHeight = false,
  }) {
    if (compact)
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final (index, child) in children.indexed) ...[
            if (index > 0) const SizedBox(height: 12),
            child,
          ],
        ],
      );
    final row = Row(
      crossAxisAlignment: equalHeight
          ? CrossAxisAlignment.stretch
          : CrossAxisAlignment.start,
      children: [
        for (final (index, child) in children.indexed) ...[
          if (index > 0) const SizedBox(width: 17),
          Expanded(child: child),
        ],
      ],
    );
    return equalHeight ? IntrinsicHeight(child: row) : row;
  }

  Widget settingGroup(
    String name,
    List<Widget> controls, {
    Widget? action,
    double headingHeight = 0,
  }) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      if (action == null)
        ConstrainedBox(
          constraints: BoxConstraints(minHeight: headingHeight),
          child: Align(
            alignment: Alignment.centerLeft,
            heightFactor: 1,
            child: title(t(name), size: 16),
          ),
        )
      else
        Row(
          children: [
            Expanded(child: title(t(name), size: 16)),
            Flexible(
              child: Align(alignment: Alignment.centerRight, child: action),
            ),
          ],
        ),
      const SizedBox(height: 10),
      settingsRows(controls),
    ],
  );

  Widget settingsRows(List<Widget> controls) => card(
    Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final (index, control) in controls.indexed) ...[
          if (index > 0) Divider(color: edge, height: 1),
          control,
        ],
      ],
    ),
    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
  );

  Widget generalTypingSettings(List<Widget> controls) => settingGroup(
    'settings.typing.general',
    controls,
    action: TextButton(
      focusNode: typingStatisticsSettingsFocus,
      style: TextButton.styleFrom(
        minimumSize: const Size(48, 48),
        visualDensity: VisualDensity.standard,
        tapTargetSize: MaterialTapTargetSize.padded,
        padding: const EdgeInsetsDirectional.only(start: 10, end: 4),
      ),
      onPressed: openTypingStatistics,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Flexible(
            child: Text(
              t('settings.typing.statistics'),
              textAlign: TextAlign.end,
            ),
          ),
          const Icon(Icons.chevron_right, size: 18),
        ],
      ),
    ),
  );

  Widget settingsManagement(bool stacked) {
    Widget link(String name, FocusNode focusNode, VoidCallback onTap) =>
        ListTile(
          contentPadding: const EdgeInsets.symmetric(horizontal: 4),
          focusNode: focusNode,
          title: label(t(name), color: ink),
          trailing: const Icon(Icons.chevron_right, size: 18),
          onTap: onTap,
        );
    final primary = [
      ('settings.analysis', analysisSettingsFocus, openAnalysisSettings),
      ('settings.backup_restore', backupEntryFocus, openBackup),
      (
        'storage.title',
        storageOverviewFocus,
        () => openStorage((page: StoragePage.overview, entry: null)),
      ),
    ];
    final extra = [
      link('settings.news_sources', feedSettingsFocus, openFeedSettings),
      link(
        'settings.packs_and_models',
        settingsResourcesFocus,
        openSettingsResources,
      ),
    ];
    if (!stacked) {
      final (name, focusNode, onTap) = primary.first;
      return split(false, [
        Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ListTile(
              contentPadding: EdgeInsets.zero,
              minTileHeight: 48,
              focusNode: focusNode,
              title: title(t(name), size: 16),
              trailing: const Icon(Icons.chevron_right, size: 18),
              onTap: onTap,
            ),
            const SizedBox(height: 10),
            settingsRows(analysisPreferenceSwitches()),
          ],
        ),
        settingGroup('settings.data_and_content', [
          for (final (name, focusNode, onTap) in primary.skip(1))
            link(name, focusNode, onTap),
          ...extra,
        ], headingHeight: 48),
      ]);
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        IntrinsicHeight(
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final (index, (name, focusNode, onTap))
                  in primary.indexed) ...[
                if (index > 0) const SizedBox(width: 8),
                Expanded(
                  child: OutlinedButton(
                    focusNode: focusNode,
                    onPressed: onTap,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: ink,
                      backgroundColor: palette.panel,
                      minimumSize: const Size(48, 48),
                      visualDensity: VisualDensity.standard,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 6,
                        vertical: 8,
                      ),
                      side: BorderSide(color: edge),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(9),
                      ),
                    ),
                    child: Text(t(name), textAlign: TextAlign.center),
                  ),
                ),
              ],
            ],
          ),
        ),
        const SizedBox(height: 8),
        card(
          Column(
            children: [
              extra.first,
              Divider(color: edge, height: 1),
              extra.last,
            ],
          ),
        ),
      ],
    );
  }

  Widget settingSwitch(String key, bool value, ValueChanged<bool>? onChanged) =>
      SwitchListTile.adaptive(
        title: label(t(key), color: ink),
        value: value,
        onChanged: onChanged,
        contentPadding: const EdgeInsets.symmetric(horizontal: 4),
      );

  List<Widget> analysisPreferenceSwitches() => [
    preferenceSwitch('settings.analysis_summary', 'summary'),
    preferenceSwitch('practice.grammar_tab', 'showStudyGrammar'),
    preferenceSwitch('practice.word_tab', 'showStudyWords'),
  ];

  Widget preferenceSwitch(String key, String setting) => settingSwitch(
    key,
    preferences.enabled(setting),
    (value) => saveStudyControl('shared', {setting: value}),
  );

  Widget languagePreferenceSwitch(
    String key,
    bool value,
    String scope,
    String group,
    String field,
  ) => settingSwitch(
    key,
    value,
    (next) => saveStudyControl(scope, {
      group: {field: next},
    }),
  );

  void saveStudyControl(String scope, Json changes) {
    pendingStudyControl = pendingStudyControl.then((_) async {
      if (mounted) await updateStudySettings(scope, changes);
    });
  }

  void editTarget(String? value) {
    if (value != null) setState(() => settingsTarget = value);
  }

  String shortcutLabel(String action) =>
      bindingLabel(preferences.shortcuts[action]!, t);

  void openShortcuts() {
    shortcutSettingsScroll = scrollOffset;
    setState(() => page = 'shortcuts');
    restoreScroll(0, keyboardFocus ? shortcutBackFocus : null);
  }

  void closeShortcuts() {
    setState(() => page = 'settings');
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || page != 'settings') return;
      if (scroll.hasClients) {
        scroll.jumpTo(
          shortcutSettingsScroll.clamp(0, scroll.position.maxScrollExtent),
        );
      }
      shortcutSettingsFocus.requestFocus();
    });
  }

  Future<void> editShortcut(
    BuildContext context,
    String command,
    bool compact,
  ) async {
    var expected = studyPreferenceVersion;
    final offset = scrollOffset;
    await showDialog<void>(
      context: context,
      barrierColor: palette.scrim,
      barrierDismissible: false,
      builder: (_) => ShortcutCaptureDialog(
        action: command,
        bindings: () => preferences.shortcuts,
        translate: t,
        compact: compact,
        onSave: (binding) async {
          var message = 'draft.error';
          final saved = await updateStudySettings(
            'shared',
            {
              'shortcuts': {...preferences.shortcuts, command: binding},
            },
            expected: expected,
            onFailure: (failure, key) {
              debugPrint(failure.toString());
              message = key;
            },
          );
          if (saved) return null;
          expected = studyPreferenceVersion;
          return message;
        },
      ),
    );
    if (mounted && page == 'shortcuts') {
      restoreScroll(offset, shortcutRows[command]);
    }
  }

  Widget shortcutSettings(bool compact) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      Row(
        children: [
          IconButton(
            constraints: const BoxConstraints.tightFor(width: 48, height: 48),
            tooltip: t('common.back'),
            focusNode: shortcutBackFocus,
            onPressed: closeShortcuts,
            icon: Icon(Icons.arrow_back, color: accent),
          ),
          Expanded(
            child: title(
              t('settings.shortcuts.title'),
              size: compact ? 21 : 28,
            ),
          ),
        ],
      ),
      const SizedBox(height: 18),
      ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 620),
        child: card(
          Column(
            children: [
              for (final (index, command)
                  in shortcutActions.entries.indexed) ...[
                if (index > 0) Divider(height: 1, color: edge),
                Builder(
                  builder: (context) => ListTile(
                    focusNode: shortcutRows[command.key],
                    contentPadding: EdgeInsets.zero,
                    minTileHeight: 54,
                    title: label(
                      t('settings.shortcuts.${command.value}'),
                      color: ink,
                    ),
                    trailing: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        label(shortcutLabel(command.key)),
                        const SizedBox(width: 6),
                        Icon(Icons.chevron_right, size: 18, color: dim),
                      ],
                    ),
                    onTap: () => editShortcut(context, command.key, compact),
                  ),
                ),
              ],
            ],
          ),
          padding: const EdgeInsets.symmetric(horizontal: 12),
        ),
      ),
      const SizedBox(height: 18),
      action(
        t('settings.shortcuts.reset'),
        () => unawaited(
          updateStudySettings('shared', {'shortcuts': defaultBindings}),
        ),
      ),
    ],
  );

  Widget referenceEditor(bool compact) {
    final draft = editPreferences!;
    final slots = draft.slots(referenceTarget);
    final effective = draft.references(
      referenceTarget,
      supported(referenceTarget),
    );
    final choices = draft.order
        .where(
          (tag) =>
              tag != referenceTarget &&
              supported(referenceTarget).contains(tag),
        )
        .toList();
    final remaining = languages
        .where((tag) => !draft.order.contains(tag))
        .toList();
    Future<void> close(bool save) async {
      final base = referenceEditBase;
      if (base == null || savingStudyPreferences) return;
      if (save) {
        final changes = <String, dynamic>{};
        if (jsonEncode(draft.order) != jsonEncode(base.settings.order)) {
          changes['referenceLanguages'] = draft.order;
        }
        final changed = <String, dynamic>{};
        for (final language in {
          ...base.settings.profiles.keys,
          ...draft.profiles.keys,
        }) {
          final prior = base.settings
              .slots(language)
              ?.where((tag) => tag.isNotEmpty)
              .toList();
          final next = draft
              .slots(language)
              ?.where((tag) => tag.isNotEmpty)
              .toList();
          if (jsonEncode(prior) != jsonEncode(next)) changed[language] = next;
        }
        if (changed.isNotEmpty) changes['profileReferences'] = changed;
        if (changes.isNotEmpty &&
            !await updateStudySettings(
              'shared',
              changes,
              expected: base.version,
            )) {
          if (mounted && identical(editPreferences, draft)) {
            referenceEditBase = (
              settings: base.settings,
              version: studyPreferenceVersion,
            );
          }
          return;
        }
      }
      if (!mounted ||
          !identical(editPreferences, draft) ||
          page != 'references')
        return;
      setState(() {
        editPreferences = null;
        referenceEditBase = null;
      });
      if (portionSetup != null) {
        returnFromPortionSetup();
      } else if (referenceReturn case final back?) {
        restoreSettings(back, referenceSettingsFocus);
      }
      referenceReturn = null;
    }

    void move(int from, int to) => setState(() {
      final moved = draft.order.removeAt(from);
      draft.order.insert(to, moved);
    });
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            backButton(
              () => close(false),
              focusNode: portionSetup == null
                  ? referenceSettingsBackFocus
                  : portionSetupBackFocus,
            ),
            title(t('settings.reference_languages')),
          ],
        ),
        const SizedBox(height: 20),
        split(compact, [
          settingGroup('settings.reference.global_order', [
            if (remaining.isNotEmpty)
              LanguagePickerField(
                t: t,
                languageName: language,
                label: 'settings.reference.add_language',
                choices: remaining,
                adding: true,
                onChanged: (value) {
                  if (identical(editPreferences, draft) &&
                      !draft.order.contains(value)) {
                    setState(() => draft.order.add(value));
                  }
                },
              ),
            if (draft.order.isNotEmpty)
              ReorderableListView(
                buildDefaultDragHandles: false,
                primary: false,
                shrinkWrap: true,
                padding: EdgeInsets.zero,
                physics: const NeverScrollableScrollPhysics(),
                onReorderItem: move,
                children: [
                  for (final (index, tag) in draft.order.indexed)
                    Column(
                      key: ValueKey(tag),
                      children: [
                        Row(
                          children: [
                            if (draft.order.length > 1)
                              ReorderableDragStartListener(
                                index: index,
                                child: MouseRegion(
                                  cursor: SystemMouseCursors.grab,
                                  child: Tooltip(
                                    message: t(
                                      'settings.reference.reorder_language',
                                      {'language': language(tag)},
                                    ),
                                    child: SizedBox.square(
                                      dimension: 44,
                                      child: Icon(
                                        Icons.drag_handle,
                                        color: dim,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                            Expanded(child: title(language(tag), size: 15)),
                            IconButton(
                              tooltip: t('draft.priority_up', {
                                'language': language(tag),
                              }),
                              onPressed: index == 0
                                  ? null
                                  : () => move(index, index - 1),
                              icon: const Icon(Icons.expand_less),
                            ),
                            IconButton(
                              tooltip: t('draft.priority_down', {
                                'language': language(tag),
                              }),
                              onPressed: index == draft.order.length - 1
                                  ? null
                                  : () => move(index, index + 1),
                              icon: const Icon(Icons.expand_more),
                            ),
                            IconButton(
                              tooltip: t('settings.reference.remove_language', {
                                'language': language(tag),
                              }),
                              onPressed: () => setState(() {
                                draft.order.removeAt(index);
                                for (final value in draft.profiles.values) {
                                  final list = (value as List).cast<String>();
                                  if (list.contains(tag)) {
                                    list.removeWhere(
                                      (slot) => slot.isEmpty || slot == tag,
                                    );
                                  }
                                }
                              }),
                              icon: const Icon(Icons.close),
                            ),
                          ],
                        ),
                        if (index != draft.order.length - 1)
                          Divider(color: edge, height: 1),
                      ],
                    ),
                ],
              ),
          ]),
          settingGroup('settings.reference.by_learning_language', [
            LanguagePickerField(
              t: t,
              languageName: language,
              value: referenceTarget,
              choices: learningLanguages,
              onChanged: (value) => setState(() => referenceTarget = value),
            ),
            settingSwitch(
              'settings.reference.inherit_order',
              slots == null,
              (value) => setState(() {
                if (value) {
                  draft.profiles.remove(referenceTarget);
                } else {
                  draft.profiles[referenceTarget] = [...effective];
                }
              }),
            ),
            for (var index = 0; index < 2; index++)
              LanguagePickerField(
                t: t,
                languageName: language,
                label: index == 0
                    ? 'settings.reference.first'
                    : 'settings.reference.second',
                value: (slots ?? effective).elementAtOrNull(index) ?? '',
                choices: choices
                    .where((tag) => tag != slots?.elementAtOrNull(1 - index))
                    .toList(),
                onChanged: slots == null
                    ? null
                    : (value) => setState(() {
                        while (slots.length <= index) {
                          slots.add('');
                        }
                        slots[index] = value;
                      }),
                allowEmpty: true,
              ),
          ]),
        ]),
        const SizedBox(height: 18),
        Align(
          alignment: Alignment.centerRight,
          child: Wrap(
            spacing: 8,
            children: [
              action(t('common.cancel'), () => close(false)),
              action(t('common.save'), () => close(true), primary: true),
            ],
          ),
        ),
      ],
    );
  }

  Widget articleImport() {
    final caller = importCaller!;
    final visit = articleImportVisit;
    final destination = caller.source.page;
    bool current() =>
        mounted && page == 'import' && visit == articleImportVisit;
    return ArticleImport(
      key: ValueKey(visit),
      t: t,
      languages: tracks
          .map((track) => track['target'] as String)
          .toSet()
          .toList(),
      languageName: language,
      initialLanguage: preferences.target,
      allowUrl: library?['canImportUrl'] == true,
      initialUrl: pendingImportUrl,
      initialFeed: pendingImportFeed,
      revision: pendingArticleEdit,
      initialTitle: pendingArticleTitle,
      initialText: pendingArticleText,
      fetchImmediately: fetchImportImmediately,
      focusBack: caller.keyboard,
      engine: engine,
      onCancel: () {
        if (!current()) return;
        final restoreFocus = caller.keyboard || keyboardFocus;
        setState(() {
          page = destination;
          libraryArticleCaller = caller.source;
        });
        restoreScroll(
          caller.scroll,
          restoreFocus ? libraryArticleCallerFocus : null,
        );
      },
      onImported: (language, imported) async {
        if (!current()) return;
        final refreshed = object(await engine.call('library'));
        if (!current()) return;
        final item = objects(refreshed['lessons']).firstWhere(
          (item) =>
              item['id'] == imported['lessonId'] &&
              item['revision'] == imported['revision'],
        );
        final queryUrl = discoverUrl(discoverSearch.text);
        setState(() {
          clearStudy();
          library = refreshed;
          if (preferences.target != language) invalidatePracticeArchive();
          preferences.target = language;
          preferences.save();
          page = origin = destination;
          if (page == 'discover' &&
              queryUrl != null &&
              matchesPublicUrl(queryUrl, item['sourceUrls']) &&
              discoverSource.isNotEmpty &&
              discoverSource !=
                  _discoverFilterKey(discoverLessonSource(item))) {
            discoverSource = '';
          }
        });
        final source = caller.source.action == _LibraryArticleAction.edit
            ? libraryArticleSource(
                _DiscoverKind.lesson,
                item,
                action: _LibraryArticleAction.edit,
              )
            : caller.source.kind == _DiscoverKind.feed
            ? libraryArticleSource(_DiscoverKind.lesson, item)
            : caller.source;
        await open(item, returnScroll: caller.scroll, source: source);
      },
    );
  }

  void openDailySettings() {
    dailyReturn = settingsOrigin();
    dailyEditorVisit++;
    setState(() => page = 'daily');
    restoreScroll(0, keyboardFocus ? dailySettingsBackFocus : null);
  }

  void closeDailySettings() {
    final origin = dailyReturn;
    if (origin == null || dailyTargetSaving) return;
    dailyReturn = null;
    restoreSettings(origin, dailySettingsFocus, revealFocus: true);
  }

  Widget dailySettings(bool compact) {
    final visit = dailyEditorVisit;
    return DailyStudyEditor(
      compact: compact,
      scrollController: scroll,
      header: Padding(
        padding: const EdgeInsets.only(bottom: 20),
        child: Row(
          children: [
            backButton(
              dailyTargetSaving ? null : closeDailySettings,
              focusNode: dailySettingsBackFocus,
            ),
            Expanded(child: title(t('settings.daily.title'))),
          ],
        ),
      ),
      t: t,
      languageName: language,
      languages: tracks
          .map((track) => track['target'] as String)
          .toSet()
          .toList(),
      initialLanguage: settingsTarget,
      getTarget: savedDailyTarget,
      saving: dailyTargetSaving,
      estimate: (target, amount) async => object(
        await engine.call('estimateStudyTime', {
          'language': target,
          'quantity': amount.quantity,
          'unit': amount.unit,
          'inputProfile': preferences.inputProfile(target),
        }),
      ),
      onCancel: closeDailySettings,
      onSave: (target, amount) async {
        if (dailyTargetSaving) return false;
        setState(() {
          dailyTargetSaving = true;
          error = '';
        });
        try {
          final saved = await engine.call('setDailyStudyTarget', {
            'language': target,
            ...dailyTargetData(amount),
          });
          if (!mounted) return false;
          setState(() {
            final current = library!;
            current['dailyStudyTargets'] = {
              ...object(current['dailyStudyTargets'] ?? {}),
              target: saved,
            };
            dailyTargetSaving = false;
          });
          if (page == 'daily') {
            if (dailyEditorVisit == visit) {
              closeDailySettings();
            } else if (dailyReturn?.keyboard == true) {
              restoreScroll(scrollOffset, dailySettingsBackFocus);
            }
          }
          return true;
        } catch (failure) {
          if (mounted) {
            setState(() => dailyTargetSaving = false);
            if (page == 'daily') {
              if (dailyEditorVisit == visit) {
                report(failure);
              } else if (dailyReturn?.keyboard == true) {
                restoreScroll(scrollOffset, dailySettingsBackFocus);
              }
            }
          }
          return false;
        }
      },
    );
  }

  Future<void> chooseJapaneseInput(BuildContext context) async {
    final current = preferences.japaneseInputMode;
    final mode = await showChoicePicker(
      context,
      title: t('settings.typing.japanese_input_mode'),
      options: [
        PickerOption('direct', t('settings.typing.direct_romaji')),
        PickerOption('japaneseIme', t('settings.typing.japanese_ime')),
      ],
      value: current,
      cancelLabel: t('common.cancel'),
    );
    if (mounted &&
        page == 'settings' &&
        settingsTarget == 'ja' &&
        mode != null &&
        mode != current) {
      saveStudyControl('ja', {
        'typing': {'inputMode': mode},
      });
    }
  }

  void openTypingStatistics() {
    final keyboard = keyboardFocus;
    typingStatisticsSettingsScroll = scrollOffset;
    setState(() => page = 'typing-statistics');
    restoreScroll(0, keyboard ? typingStatisticsBackFocus : null);
  }

  void closeTypingStatistics() {
    setState(() => page = 'settings');
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || page != 'settings') return;
      if (scroll.hasClients) {
        scroll.jumpTo(
          typingStatisticsSettingsScroll.clamp(
            0,
            scroll.position.maxScrollExtent,
          ),
        );
      }
      typingStatisticsSettingsFocus.requestFocus();
    });
  }

  Widget typingStatisticsSettings() => Align(
    alignment: Alignment.topLeft,
    child: ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 520),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              backButton(
                closeTypingStatistics,
                focusNode: typingStatisticsBackFocus,
              ),
              Expanded(child: title(t('settings.typing.statistics'))),
            ],
          ),
          const SizedBox(height: 20),
          card(
            Column(
              children: [
                preferenceSwitch('settings.typing.show_statistics', 'stats'),
                Divider(color: edge, height: 1),
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 4,
                    vertical: 8,
                  ),
                  child: Row(
                    children: [
                      Expanded(
                        child: label(
                          t('settings.typing.pace_unit'),
                          color: ink,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Semantics(
                        container: true,
                        explicitChildNodes: true,
                        label: t('settings.typing.pace_unit'),
                        child: SegmentedButton<String>(
                          showSelectedIcon: false,
                          style: ButtonStyle(
                            visualDensity: VisualDensity.standard,
                            minimumSize: const WidgetStatePropertyAll(
                              Size(64, 44),
                            ),
                            side: WidgetStatePropertyAll(
                              BorderSide(color: edge),
                            ),
                            backgroundColor: WidgetStateProperty.resolveWith(
                              (states) => states.contains(WidgetState.selected)
                                  ? tint
                                  : palette.panel,
                            ),
                            foregroundColor: WidgetStateProperty.resolveWith(
                              (states) => states.contains(WidgetState.selected)
                                  ? accent
                                  : ink,
                            ),
                            shape: WidgetStatePropertyAll(
                              RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(10),
                              ),
                            ),
                          ),
                          segments: [
                            for (final unit in ['cpm', 'wpm'])
                              ButtonSegment(
                                value: unit,
                                label: Text(t('settings.typing.$unit')),
                              ),
                          ],
                          selected: {preferences.pace},
                          onSelectionChanged: (units) => saveStudyControl(
                            'shared',
                            {'pace': units.single},
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ],
            ),
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
          ),
        ],
      ),
    ),
  );

  SettingsReturn settingsOrigin() =>
      (page: page, scroll: scrollOffset, keyboard: keyboardFocus);

  void restoreSettings(
    SettingsReturn origin,
    FocusNode focus, {
    bool revealFocus = false,
  }) {
    setState(() => page = origin.page);
    if (!origin.keyboard || !revealFocus) {
      restoreScroll(origin.scroll, origin.keyboard ? focus : null);
      return;
    }
    restoreScroll(origin.scroll);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final anchor = focus.context;
      if (mounted && page == origin.page && anchor?.mounted == true) {
        unawaited(
          Scrollable.ensureVisible(
            anchor!,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
          ),
        );
        focus.requestFocus();
      }
    });
  }

  Future<void> refreshRemoteLlmSummary() async {
    try {
      final results = await Future.wait([
        engine.call('listRemoteProviderProfiles', {}),
        engine.call('getTaskModelRoutes', {}),
      ]);
      if (!mounted) return;
      setState(() {
        remoteProfilesSummary = objects(results[0]);
        taskRoutingSummary = object(results[1]);
      });
    } catch (_) {
      // Best-effort refresh for summary badges and Study routing state.
    }
  }

  void openRemoteLlm(String screen) {
    remoteLlmReturn = settingsOrigin();
    remoteLlmReturnFocus = screen == 'model-routing'
        ? modelRoutingFocus
        : apiProfilesFocus;
    setState(() => page = screen);
    restoreScroll(0);
  }

  void closeRemoteLlm() {
    if (remoteLlmReturn case final back?) {
      final focusNode = remoteLlmReturnFocus ?? apiProfilesFocus;
      remoteLlmReturn = null;
      remoteLlmReturnFocus = null;
      restoreSettings(back, focusNode);
    } else {
      setState(() => page = 'analysis-settings');
    }
    unawaited(refreshRemoteLlmSummary());
  }

  void openAnalysisSettings() {
    analysisReturn = settingsOrigin();
    setState(() => page = 'analysis-settings');
    restoreScroll(0, keyboardFocus ? analysisSettingsBackFocus : null);
    unawaited(refreshRemoteLlmSummary());
  }

  void closeAnalysisSettings() {
    if (analysisReturn case final back?) {
      analysisReturn = null;
      restoreSettings(back, analysisSettingsFocus);
    }
  }

  void openSettingsResources() =>
      unawaited(navigate('resources', fromSettings: settingsOrigin()));

  void openReferenceSettings({String? learningLanguage}) {
    referenceReturn = learningLanguage == null ? settingsOrigin() : null;
    setState(() {
      editPreferences = preferences.copy();
      referenceEditBase = (
        settings: preferences,
        version: studyPreferenceVersion,
      );
      referenceTarget = learningLanguage ?? settingsTarget;
      page = 'references';
    });
    if (learningLanguage == null) {
      restoreScroll(0, keyboardFocus ? referenceSettingsBackFocus : null);
    }
  }

  Future<void> setCrossArticleReview(bool enabled) async {
    setState(() => savingCrossArticleReview = true);
    try {
      final committed = await engine.call('setCrossArticleReview', {
        'enabled': enabled,
      });
      if (mounted) library?['canReviewAcrossArticles'] = committed;
    } catch (failure) {
      report(failure);
    } finally {
      if (mounted) setState(() => savingCrossArticleReview = false);
    }
  }

  Widget analysisSettings() {
    final effective = preferences.references(
      settingsTarget,
      supported(settingsTarget),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            backButton(
              closeAnalysisSettings,
              focusNode: analysisSettingsBackFocus,
            ),
            Expanded(child: title(t('settings.analysis'))),
          ],
        ),
        const SizedBox(height: 14),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 680),
          child: card(
            Column(
              children: ListTile.divideTiles(
                color: edge,
                tiles: [
                  ...analysisPreferenceSwitches(),
                  if (library?['canReviewAcrossArticles']
                      case final bool enabled)
                    settingSwitch(
                      'settings.cross_article_review',
                      enabled,
                      savingCrossArticleReview ? null : setCrossArticleReview,
                    ),
                  ListTile(
                    focusNode: referenceSettingsFocus,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 4),
                    title: title(t('settings.reference_languages'), size: 14),
                    trailing: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        label(
                          effective.isEmpty
                              ? t('settings.reference.none')
                              : effective
                                    .map(language)
                                    .join(locale == 'en' ? ', ' : '、'),
                        ),
                        const SizedBox(width: 8),
                        const Icon(Icons.chevron_right, size: 18),
                      ],
                    ),
                    onTap: openReferenceSettings,
                  ),
                  ListTile(
                    focusNode: settingsResourcesFocus,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 4),
                    title: title(t('settings.packs_and_models'), size: 14),
                    trailing: const Icon(Icons.chevron_right, size: 18),
                    onTap: openSettingsResources,
                  ),
                  ListTile(
                    focusNode: modelRoutingFocus,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 4),
                    title: title(t('llm.routing.title'), size: 14),
                    trailing: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        label(
                          t(
                            isCustomRouting(taskRoutingSummary)
                                ? 'llm.routing.custom'
                                : 'llm.routing.local_default',
                          ),
                        ),
                        const SizedBox(width: 8),
                        const Icon(Icons.chevron_right, size: 18),
                      ],
                    ),
                    onTap: () => openRemoteLlm('model-routing'),
                  ),
                  ListTile(
                    focusNode: apiProfilesFocus,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 4),
                    title: title(t('llm.profiles.title'), size: 14),
                    trailing: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        label(
                          t('llm.profiles.count', {
                            'count': remoteProfilesSummary.length,
                          }),
                        ),
                        const SizedBox(width: 8),
                        const Icon(Icons.chevron_right, size: 18),
                      ],
                    ),
                    onTap: () => openRemoteLlm('api-profiles'),
                  ),
                ],
              ).toList(),
            ),
          ),
        ),
      ],
    );
  }

  Widget auxiliary(BuildContext context, bool compact) {
    if (page == 'analysis-settings') return analysisSettings();
    if (page == 'api-profiles' ||
        page == 'api-profile-editor' ||
        page == 'model-routing') {
      return RemoteLlmWorkspace(
        engine: engine,
        t: t,
        screen: page,
        compact: compact,
        onNavigate: (next) {
          setState(() => page = next);
          restoreScroll(0);
        },
        onBack: closeRemoteLlm,
        onChanged: (profiles, routing) {
          if (!mounted) return;
          setState(() {
            remoteProfilesSummary = profiles;
            taskRoutingSummary = routing;
          });
        },
      );
    }
    if (page == 'typing-statistics') return typingStatisticsSettings();
    if (resourceTransferOpen) {
      return ResourceTransferScreen(
        engine: engine,
        t: t,
        expectedPackId: resourceImportPackId,
        expectedKind: resourceImportKind,
        expectedVariant: resourceImportVariant,
        keyboardEntry: resourceTransferKeyboard,
        recovered: recoveredResourceImport,
        storageSnapshot: storageSnapshot,
        refreshStorage: loadStorage,
        activate: activateResource,
        onClose: (installed) {
          final recommendation = resourceRecommendation;
          final installedEntry = recommendation == null || installed == null
              ? null
              : objects(storageSnapshot?['entries'] ?? const [])
                    .where(
                      (item) =>
                          item['release']?['packId'] == installed['packId'] &&
                          item['release']?['revision'] == installed['revision'],
                    )
                    .firstOrNull;
          setState(() {
            resourceTransferOpen = false;
            recoveredResourceImport = null;
            resourceImportPackId = null;
            resourceImportKind = null;
            resourceImportVariant = null;
            if (resourceTransferKeyboard && installedEntry != null) {
              storageReturnRoute = (
                page: StoragePage.detail,
                entry: installedEntry['id'] as String,
              );
            }
          });
          restoreScroll(resourceTransferScroll);
          if (resourceTransferKeyboard) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (!mounted || resourceTransferOpen || !viewingStorage) return;
              final focus =
                  [
                    if (recommendation != null) recommendedPackFocus,
                    if (installedEntry != null) storageOpenerFocus,
                    resourceImportFocus,
                    storageFallbackFocus,
                  ].firstWhere(
                    (node) => node.context?.mounted == true,
                    orElse: () => storageFallbackFocus,
                  );
              final anchor = focus.context;
              if (anchor?.mounted != true) return;
              unawaited(
                Scrollable.ensureVisible(
                  anchor!,
                  alignmentPolicy:
                      ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
                ),
              );
              focus.requestFocus();
            });
          }
        },
      );
    }
    if (page == 'feed-settings') {
      return FeedSettings(
        engine: engine,
        t: t,
        languageName: language,
        initialLanguage: feedReturn == 'settings'
            ? settingsTarget
            : preferences.target,
        onBack: closeFeedSettings,
      );
    }
    if (page == 'resources' || storageRoutes.isNotEmpty) {
      return StorageScreen(
        t: t,
        compact: compact,
        snapshot: storageSnapshot,
        route: storageRoutes.lastOrNull?.route,
        onOpen: openStorage,
        onBack: closeStorage,
        onReleaseRemoved: closeRemovedRelease,
        backFocus: storageBackFocus,
        focusFor: storageFocusFor,
        importFocus: resourceImportFocus,
        focusRecommendation: (packId) =>
            resourceRecommendation == packId ? recommendedPackFocus : null,
        onImportRecommendation: library?['canImportResources'] == true
            ? (packId) =>
                  openResourceTransfer(packId: packId, recommended: true)
            : null,
        resourceBackFocus: portionSetup != null
            ? portionSetupBackFocus
            : settingsResourceReturn != null
            ? settingsResourcesBackFocus
            : null,
        onImport: library?['canImportResources'] == true
            ? (packId) => openResourceTransfer(packId: packId)
            : null,
        onImportModel: library?['canImportModels'] == true
            ? () => openResourceTransfer(kind: 'languageModel')
            : null,
        onImportTranslation: library?['canImportTranslationModels'] == true
            ? (direction) => openResourceTransfer(
                kind: 'translationModel',
                variant: direction,
              )
            : null,
        onImportSpeech: library?['canImportSpeechModels'] == true
            ? (language) =>
                  openResourceTransfer(kind: 'speechModel', variant: language)
            : null,
        engine: engine,
        onRefresh: loadStorage,
        loadFailed: storageLoadFailed,
        onActivateRelease: activateResource,
        references: (target) =>
            preferences.references(target, supported(target)),
        canRebuild:
            (library?['canRebuildAnalysis'] ?? library?['canAnalyze']) == true,
        languageName: language,
        attribution: card(
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final item in sources.entries.where(
                (item) => item.key != 'editorial',
              ))
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 6),
                  child: Wrap(
                    spacing: 12,
                    children: [
                      source(item.key),
                      label(object(item.value)['license'] as String),
                    ],
                  ),
                ),
            ],
          ),
        ),
      );
    }
    if (page == 'import') return articleImport();
    if (page == 'daily') return dailySettings(compact);
    if (page == 'references') return referenceEditor(compact);
    if (page == 'shortcuts') return shortcutSettings(compact);
    if (page == 'backup') return backupSettings();
    if (page == 'settings') {
      final referenceNames = preferences
          .references(settingsTarget, supported(settingsTarget))
          .map(language)
          .join(locale == 'en' ? ', ' : '、');
      final daily = savedDailyTarget(settingsTarget);
      final languageOptions = <Widget>[
        if (settingsTarget == 'ja') ...[
          languagePreferenceSwitch(
            'settings.typing.kana_readings',
            preferences.showFurigana,
            'ja',
            'display',
            'showFurigana',
          ),
          languagePreferenceSwitch(
            'settings.typing.romaji_hints',
            preferences.showRomajiOnKana,
            'ja',
            'display',
            'showRomajiOnKana',
          ),
          ListTile(
            contentPadding: const EdgeInsets.symmetric(horizontal: 4),
            title: label(t('settings.typing.input_mode'), color: ink),
            subtitle: label(
              t(
                preferences.japaneseInputMode == 'japaneseIme'
                    ? 'settings.typing.japanese_ime'
                    : 'settings.typing.direct_romaji',
              ),
            ),
            trailing: const Icon(Icons.chevron_right, size: 18),
            onTap: () => chooseJapaneseInput(context),
          ),
          if (preferences.japaneseInputMode == 'direct')
            languagePreferenceSwitch(
              'settings.typing.lenient_matching',
              preferences.lenientRomajiMatching,
              'ja',
              'typing',
              'lenientRomajiMatching',
            ),
        ] else if (settingsTarget == 'en')
          languagePreferenceSwitch(
            'settings.typing.ipa',
            preferences.showIPA,
            'en',
            'display',
            'showIPA',
          ),
      ];
      final languageCard = card(
        Row(
          children: [
            Expanded(
              child: ExcludeSemantics(
                child: title(t('language.learning_language'), size: 15),
              ),
            ),
            Flexible(
              child: LanguagePickerField(
                t: t,
                languageName: language,
                value: settingsTarget,
                choices: learningLanguages,
                focusNode: settingsLanguageFocus,
                showLabel: false,
                onChanged: editTarget,
              ),
            ),
          ],
        ),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
      );
      final dailyLabel = title(t('settings.daily.title'), size: 15);
      final dailyValue = label(
        studyAmount(t, daily.unit, daily.quantity),
        color: accent,
      );
      final dailyCard = card(
        InkWell(
          focusNode: dailySettingsFocus,
          onTap: openDailySettings,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
            child: Row(
              children: [
                Expanded(
                  child: compact
                      ? Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          children: [dailyLabel, dailyValue],
                        )
                      : dailyLabel,
                ),
                if (!compact) Flexible(child: dailyValue),
                const Icon(Icons.chevron_right, size: 17),
              ],
            ),
          ),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
      );
      final referenceLabel = title(t('settings.reference_languages'), size: 15);
      final referenceValue = label(
        referenceNames.isEmpty ? t('settings.reference.none') : referenceNames,
        color: accent,
      );
      final referencesCard = card(
        InkWell(
          focusNode: referenceSettingsFocus,
          onTap: openReferenceSettings,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
            child: Row(
              children: [
                Expanded(
                  child: compact
                      ? Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          children: [referenceLabel, referenceValue],
                        )
                      : referenceLabel,
                ),
                if (!compact) Flexible(child: referenceValue),
                const Icon(Icons.chevron_right, size: 17),
              ],
            ),
          ),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
      );
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(t('nav.settings')),
          const SizedBox(height: 24),
          if (compact) ...[
            languageCard,
            const SizedBox(height: 12),
            split(false, [dailyCard, referencesCard], equalHeight: true),
          ] else
            split(false, [
              languageCard,
              dailyCard,
              referencesCard,
            ], equalHeight: true),
          const SizedBox(height: 12),
          card(
            split(compact, [
              select(
                name: t('draft.locale'),
                value: locale,
                inline: true,
                options: [
                  DropdownMenuItem(
                    value: 'zh-CN',
                    child: Text(
                      widget.catalogs['zh-CN']!['language.name.zh'] as String,
                    ),
                  ),
                  DropdownMenuItem(
                    value: 'en',
                    child: Text(
                      widget.catalogs['en']!['language.name.en'] as String,
                    ),
                  ),
                ],
                onChanged: changeLocale,
              ),
              select(
                name: t('settings.appearance.title'),
                value: preferences.appearance,
                inline: true,
                options: [
                  for (final mode in ['system', 'light', 'dark'])
                    DropdownMenuItem(
                      value: mode,
                      child: Text(t('settings.appearance.$mode')),
                    ),
                ],
                onChanged: (mode) {
                  if (mode == null) return;
                  saveStudyControl('shared', {'appearance': mode});
                },
              ),
            ]),
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          ),
          const SizedBox(height: 24),
          split(compact, [
            if (languageOptions.isNotEmpty)
              settingGroup(
                settingsTarget == 'ja'
                    ? 'settings.typing.japanese_options'
                    : 'settings.typing.english_options',
                languageOptions,
                headingHeight: compact ? 0 : 48,
              ),
            generalTypingSettings([
              preferenceSwitch(
                'settings.typing.auto_skip_punctuation',
                'autoSkipPunctuation',
              ),
              preferenceSwitch(
                'settings.typing.haptic_feedback',
                'hapticFeedback',
              ),
              ListTile(
                focusNode: shortcutSettingsFocus,
                contentPadding: const EdgeInsets.symmetric(horizontal: 4),
                title: label(t('settings.shortcuts.title'), color: ink),
                trailing: const Icon(Icons.chevron_right, size: 18),
                onTap: openShortcuts,
              ),
              preferenceSwitch(
                'settings.typing.hide_soft_keyboard',
                'hideSoftKeyboard',
              ),
            ]),
          ]),
          const SizedBox(height: 20),
          settingsManagement(compact || settingsTarget == 'ko'),
        ],
      );
    }
    return const SizedBox.shrink();
  }

  Widget summaryPanel() => articleSummary(
    lesson!,
    overviewResult,
    activeReferences,
    speak: canSpeakSummary(overviewResult?['summary']) || hasBrowserSpeech
        ? () => speakOverview('summary')
        : null,
    retry: retryOverview,
    retryTranslation: retryOverviewTranslation,
  );

  Widget? articleSummarySources(Json article, Json generated) {
    final evidence = generated['evidence'];
    if (evidence is! List) return null;
    final lines = objects(article['sentences']);
    final cited = evidence
        .whereType<int>()
        .where((index) => index >= 0 && index < lines.length)
        .toList();
    if (cited.isEmpty) return null;
    final language = article['target'] as String;
    return ExpansionTile(
      key: ValueKey((article['id'], article['revision'], generated['digest'])),
      tilePadding: EdgeInsets.zero,
      childrenPadding: const EdgeInsets.only(bottom: 4),
      expandedAlignment: Alignment.centerLeft,
      expandedCrossAxisAlignment: CrossAxisAlignment.start,
      shape: const Border(),
      title: Text(t('practice.summary.sources')),
      children: [
        for (final index in cited)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ?dialogueSpeaker(lines[index]['speaker']),
                annotatedSentence(lines[index], language, 16) ??
                    Text(lines[index]['text'] as String),
              ],
            ),
          ),
      ],
    );
  }

  Widget articleSummary(
    Json article,
    Json? result,
    List<String> references, {
    VoidCallback? speak,
    required VoidCallback retry,
    required void Function(String reference, String digest) retryTranslation,
  }) {
    final generated = result?['summary'];
    final item = generated ?? article['summary'];
    final summary = item == null ? null : object(item);
    final digest = generated is Map ? generated['digest'] as String? : null;
    final states = result?['translationStates'];
    final perReference = generated != null && states is Map;
    final translations = object(summary?['translations'] ?? const {});
    final heading = generated != null
        ? 'practice.summary.local'
        : summary != null
        ? 'practice.summary.pack'
        : 'practice.summary.label';
    final status = perReference
        ? null
        : switch (result?['state']) {
            'pending' =>
              generated != null
                  ? 'practice.summary.preparing_translations'
                  : 'practice.summary.preparing',
            'failed' => 'practice.summary.failed',
            _ => summary == null ? 'practice.summary.unavailable' : null,
          };
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Expanded(child: title(t(heading), size: 17)),
              if (summary != null && speak != null)
                SpeakerButton(
                  label: t('a11y.read_summary'),
                  color: accent,
                  onPressed: speak,
                ),
            ],
          ),
          if (summary != null) ...[
            title(summary['text'] as String, size: 16),
            for (final tag in references)
              summaryTranslation(
                tag,
                translations[tag] as String?,
                perReference ? states[tag] as String? : null,
                digest,
                retryTranslation,
              ),
            if (generated is Map)
              ?articleSummarySources(article, object(generated)),
          ],
          if (status != null)
            Padding(
              padding: const EdgeInsets.only(top: 7),
              child: Semantics(liveRegion: true, child: label(t(status))),
            ),
          if (!perReference && result?['state'] == 'failed')
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: action(t('practice.summary.retry'), retry),
            ),
        ],
      ),
    );
  }

  Widget summaryTranslation(
    String tag,
    String? text,
    String? state,
    String? digest,
    void Function(String reference, String digest) retryTranslation,
  ) {
    final values = {'language': language(tag)};
    final canRetry =
        text == null &&
        digest != null &&
        (state == 'failed' || state == 'unavailable');
    final String? status = state == 'pending'
        ? t('practice.summary.translation_preparing', values)
        : null;
    final content = text ?? status;
    if (content == null && !canRetry)
      return SizedBox.shrink(key: ValueKey(tag));
    return Padding(
      key: ValueKey(tag),
      padding: const EdgeInsets.only(top: 7),
      child: TranslationResultRow(
        focusColor: accent,
        content: content == null
            ? const SizedBox.shrink()
            : Semantics(liveRegion: state == 'pending', child: label(content)),
        retryButton: !canRetry
            ? null
            : (focus, retainFocus) => action(
                t(
                  state == 'failed'
                      ? 'practice.summary.translation_retry'
                      : 'practice.summary.translation_prepare',
                  values,
                ),
                () {
                  retainFocus();
                  retryTranslation(tag, digest);
                },
                focusNode: focus,
              ),
      ),
    );
  }

  VoidCallback? overviewStartAction(_NextLessonOverview? next) {
    if (next != null) {
      return next.preview['checkpoint']['complete'] == true
          ? null
          : () => unawaited(startNextCourseLesson(next));
    }
    return overview &&
            lesson != null &&
            archivedPractice == null &&
            !complete &&
            reviewState.occurrence == null
        ? startStudy
        : null;
  }

  Widget overviewStartButton(VoidCallback start, {required bool compact}) =>
      SizedBox(
        width: compact ? double.infinity : 145,
        height: 48,
        child: action(t('practice.begin'), start, primary: true),
      );

  Widget articleOverview(bool compact, VoidCallback? start) => overviewLayout(
    compact,
    lesson!,
    back: exitOverview,
    backFocus: overviewBackFocus,
    speak: hasPassageAudio ? () => speakOverview('passage') : null,
    summary: preferences.enabled('summary') ? summaryPanel() : null,
    start: start,
  );

  Widget overviewLayout(
    bool compact,
    Json article, {
    required VoidCallback back,
    required FocusNode backFocus,
    VoidCallback? speak,
    Widget? summary,
    VoidCallback? start,
  }) {
    final sentences = objects(article['sentences']);
    final language = article['target'] as String;
    final fontSize = compact ? 23.0 : 33.0;
    final original = card(
      ConstrainedBox(
        constraints: BoxConstraints(minHeight: compact ? 175 : 300),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (speak != null)
              Align(
                alignment: Alignment.centerRight,
                child: SpeakerButton(
                  label: t(passageSpeechKey(article)),
                  color: accent,
                  onPressed: speak,
                ),
              ),
            for (final (index, line) in sentences.indexed)
              Padding(
                padding: const EdgeInsets.only(top: 12),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    ?dialogueSpeaker(
                      line['speaker'],
                      index == 0 ? null : sentences[index - 1]['speaker'],
                    ),
                    annotatedSentence(line, language, fontSize) ??
                        Text(
                          line['text'] as String,
                          style: TextStyle(fontSize: fontSize),
                        ),
                  ],
                ),
              ),
          ],
        ),
      ),
      color: paper,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            backButton(back, focusNode: backFocus),
            Expanded(
              child: Semantics(
                header: true,
                child: title(t('article.overview')),
              ),
            ),
          ],
        ),
        const SizedBox(height: 14),
        title(article['title'] as String, size: compact ? 29 : 36),
        const SizedBox(height: 8),
        Wrap(
          spacing: 10,
          runSpacing: 2,
          children: [
            if ((article['author'] as String).isNotEmpty)
              label(article['author'] as String),
            articleAttribution(article),
          ],
        ),
        const SizedBox(height: 22),
        if (summary == null)
          original
        else
          Flex(
            direction: compact ? Axis.vertical : Axis.horizontal,
            crossAxisAlignment: compact
                ? CrossAxisAlignment.stretch
                : CrossAxisAlignment.start,
            children: [
              Expanded(flex: compact ? 0 : 175, child: original),
              SizedBox(width: compact ? 0 : 20, height: compact ? 12 : 0),
              Expanded(flex: compact ? 0 : 100, child: summary),
            ],
          ),
        if (start != null) ...[
          const SizedBox(height: 22),
          overviewStartButton(start, compact: compact),
        ],
      ],
    );
  }

  String? romanization(Json unit) {
    final spelling =
        unit['romaji'] as String? ??
        (unit['reading'] == null
            ? null
            : (unit['keys'] as List).cast<String>().firstOrNull);
    final pronunciation = unit['pronunciation'] as String?;
    return spelling != null && pronunciation != null
        ? '$spelling ($pronunciation)'
        : spelling;
  }

  void selectReadingWord(int position) {
    if (focus) {
      openFocusLookup(word: position);
      return;
    }
    setState(() {
      wordOverride = position;
      senses = [];
      if (!preferences.enabled('showStudyWords')) peek = true;
      tab = 'word';
    });
    lookup();
  }

  bool get keyboardFocus =>
      FocusManager.instance.highlightMode == FocusHighlightMode.traditional &&
      !inputFocus.hasFocus;

  void switchFocusMode({required bool restoreControl}) {
    setState(() {
      focus = !focus;
      peek = false;
      lookupReturnFocus = null;
    });
    if (restoreControl) modeFocus.requestFocus();
    if (restoreControl && !focus) {
      final selected = selection;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final control = modeFocus.context;
        if (mounted &&
            studying &&
            !focus &&
            identical(selection, selected) &&
            control != null &&
            control.mounted) {
          Scrollable.ensureVisible(
            control,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtStart,
          );
        }
      });
    } else {
      revealTypingTarget();
    }
  }

  void openFocusLookup({int? word}) {
    final opener = FocusManager.instance.primaryFocus;
    final keyboard = keyboardFocus;
    setState(() {
      lookupReturnFocus = opener is FocusScopeNode || opener == inputFocus
          ? null
          : opener;
      peek = true;
      if (word != null) {
        wordOverride = word;
        senses = [];
      }
    });
    if (keyboard) {
      closeLookupFocus.requestFocus();
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final control = closeLookupFocus.context;
        if (mounted && focus && peek && control != null && control.mounted) {
          Scrollable.ensureVisible(
            control,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
          );
        }
      });
    }
    if (word != null) unawaited(lookup());
  }

  void dismissFocusLookup({required bool restoreControl}) {
    final opener = lookupReturnFocus;
    setState(() {
      lookupReturnFocus = null;
      peek = false;
    });
    if (!restoreControl) return;
    if (opener?.context?.mounted == true && opener!.canRequestFocus) {
      opener.requestFocus();
    } else {
      lookupFocus.requestFocus();
    }
  }

  Widget unit(
    Json unit,
    int line,
    int position,
    bool compact,
    bool skipped,
    TypingVisualCursor cursor,
  ) {
    final visible = unit['text'] as String;
    final keys = inputKeys(unit, line, position);
    final japanese = lesson!['target'] == 'ja';
    final reading = japanese && preferences.showFurigana
        ? unit['reading'] as String?
        : null;
    final romaji = japanese && preferences.showRomajiOnKana
        ? romanization(unit)
        : null;
    final kanaLine =
        reading ??
        (romaji != null &&
                preferences.showFurigana &&
                unit['pronunciation'] != null
            ? ' '
            : null);
    final active = line == cursor.sentence && position == cursor.unit;
    final done =
        !skipped &&
        (line < cursor.sentence ||
            (line == cursor.sentence && position < cursor.unit));
    final inkColor = active
        ? accent
        : done
        ? ink
        : palette.ghost;
    final fontSize = compact ? 25.0 : 35.0;
    final currentHint = active ? cursor.typed : '';
    final latin = lesson!['target'] == 'en';
    final style = TextStyle(
      fontSize: fontSize,
      color: inkColor,
      fontFamily: latin ? 'Georgia' : 'TypologueCJK',
      fontFamilyFallback: const ['TypologueCJK'],
    );
    final text = latin && active && currentHint.isNotEmpty
        ? Text.rich(
            TextSpan(
              style: style,
              children: [
                TextSpan(
                  text: visible.substring(0, currentHint.length),
                  style: TextStyle(color: ink),
                ),
                TextSpan(
                  text: visible.substring(currentHint.length),
                  style: TextStyle(color: dim),
                ),
              ],
            ),
            semanticsLabel: visible,
          )
        : Text(visible, style: style);
    final presented = DecoratedBox(
      key: active ? passageCaretAnchor : null,
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(4),
        color: active ? (cursor.rejected ? palette.rejected : tint) : null,
      ),
      child: text,
    );
    final tappable =
        line == lineIndex && keys.isNotEmpty && visible.trim().isNotEmpty;
    return Column(
      key: active ? typingTargetStart : null,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (latin || romaji != null || kanaLine != null)
          SizedBox(
            height: latin ? 10 : (romaji != null && kanaLine != null ? 32 : 16),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.end,
              children: [
                if (romaji != null)
                  Padding(
                    padding: unit['pronunciation'] != null
                        ? const EdgeInsets.symmetric(horizontal: 5)
                        : EdgeInsets.zero,
                    child: label(romaji, size: 11, color: accent),
                  ),
                if (kanaLine != null) label(kanaLine, size: 12),
              ],
            ),
          ),
        if (tappable)
          InkWell(onTap: () => selectReadingWord(position), child: presented)
        else
          presented,
      ],
    );
  }

  ({ReadingPart whole, List<ReadingPart> fragments}) japaneseReading(
    Json unit,
  ) {
    final showKana = preferences.showFurigana;
    final showRomaji = preferences.showRomajiOnKana;
    final fragments = [
      for (final part in objects(unit['readingFragments'] ?? const []))
        (
          text: part['text'] as String,
          kana: showKana ? part['kana'] as String : '',
          romaji: showRomaji ? part['romaji'] as String : '',
        ),
    ];
    return (
      whole: (
        text: unit['text'] as String,
        kana: showKana ? unit['reading'] as String? ?? '' : '',
        romaji: !showRomaji
            ? ''
            : fragments.isEmpty
            ? romanization(unit) ?? ''
            : fragments.map((part) => part.romaji).join(' '),
      ),
      fragments: fragments,
    );
  }

  Widget readingLine(
    int line,
    Json entry,
    bool compact,
    Set<(int, int)> skipped,
    TypingVisualCursor cursor,
  ) {
    final units = objects(entry['units']);
    if (lesson!['target'] != 'ja') {
      return Wrap(
        crossAxisAlignment: WrapCrossAlignment.end,
        children: groupTrailingPunctuationWidgets([
          for (final (position, value) in units.indexed)
            (
              text: value['text'] as String,
              widgets: [
                unit(
                  value,
                  line,
                  position,
                  compact,
                  skipped.contains((line, position)),
                  cursor,
                ),
              ],
            ),
        ]),
      );
    }
    return LayoutBuilder(
      builder: (context, constraints) {
        return Wrap(
          crossAxisAlignment: WrapCrossAlignment.end,
          children: groupTrailingPunctuationWidgets([
            for (final (position, value) in units.indexed)
              () {
                final released = skipped.contains((line, position));
                if (value['reading'] == null && value['romaji'] == null) {
                  return (
                    text: value['text'] as String,
                    widgets: [
                      unit(value, line, position, compact, released, cursor),
                    ],
                  );
                }
                final reading = japaneseReading(value);
                final keys = inputKeys(value, line, position);
                final active =
                    line == cursor.sentence && position == cursor.unit;
                final typed = active ? cursor.typed : '';
                final hint = active ? inputHint(value, keys, typed) ?? '' : '';
                final pieces =
                    ReadingWord(
                      whole: reading.whole,
                      fragments: reading.fragments,
                      fontSize: compact ? 25 : 35,
                      active: active,
                      done:
                          !released &&
                          (line < cursor.sentence ||
                              (line == cursor.sentence &&
                                  position < cursor.unit)),
                      rejected: cursor.rejected,
                      typed: typed,
                      hint: hint,
                      onTap:
                          line == lineIndex &&
                              keys.isNotEmpty &&
                              reading.whole.text.trim().isNotEmpty
                          ? () => selectReadingWord(position)
                          : null,
                    ).layout(
                      context,
                      constraints.maxWidth,
                      caretAnchor: active ? passageCaretAnchor : null,
                    );
                if (active) {
                  pieces[0] = KeyedSubtree(
                    key: typingTargetStart,
                    child: pieces.first,
                  );
                  if (pieces.length > 1) {
                    pieces[pieces.length - 1] = KeyedSubtree(
                      key: typingTargetEnd,
                      child: pieces.last,
                    );
                  }
                }
                return (text: value['text'] as String, widgets: pieces);
              }(),
          ]),
        );
      },
    );
  }

  Iterable<(int, Json)> visibleLines(int centre) {
    if (activeWork == null) return sentences.indexed;
    final first = (centre - 2).clamp(0, centre);
    return sentences
        .skip(first)
        .take(centre + 7 - first)
        .indexed
        .map((entry) => (first + entry.$1, entry.$2));
  }

  bool get hasRecording =>
      studyAudioAvailable ??
      (activeWork == null &&
          !(lesson?['source'] as String? ?? '').startsWith('local-'));

  bool get hasBrowserSpeech =>
      lesson != null && localSpeech.available(lesson!['target'] as String);

  bool get hasPassageClip =>
      studyOverviewSpeech?['passageClip'] as bool? ?? hasRecording;

  List<int>? get overviewSentenceClips =>
      (studyOverviewSpeech?['sentenceClips'] as List?)?.cast<int>();

  bool get hasPassageAudio =>
      hasPassageClip ||
      overviewSentenceClips?.isNotEmpty == true ||
      hasBrowserSpeech;

  bool canSpeakSummary(Object? generated) => generated is Map
      ? generated['speechDigest'] is String
      : studyOverviewSpeech?['summary'] as bool? ?? hasRecording;

  bool hasNativeSpeech(int sentence, int? unit) {
    final key = unit == null ? 'sentences' : 'words';
    final rows = studyNativeSpeech?[key];
    if (rows is! List || sentence < 0 || sentence >= rows.length) return false;
    final entry = rows[sentence];
    return unit == null
        ? entry == true
        : entry is List &&
              unit >= 0 &&
              unit < entry.length &&
              entry[unit] == true;
  }

  bool canSpeakAt(int sentence, {int? unit}) {
    final lines = lesson?['sentences'];
    if (lines is! List || sentence < 0 || sentence >= lines.length)
      return false;
    final line = lines[sentence] as Map;
    final native = hasNativeSpeech(sentence, unit);
    final audioAvailable = hasRecording || hasBrowserSpeech;
    if (unit == null) {
      return (line['text'] as String).trim().isNotEmpty &&
          (native || audioAvailable);
    }
    final units = line['units'] as List;
    if (unit < 0 || unit >= units.length) return false;
    final word = units[unit] as Map;
    return (word['text'] as String).trim().isNotEmpty &&
        (native || ((word['keys'] as List).isNotEmpty && audioAvailable));
  }

  Widget studyTranslation(String language, {bool divider = true}) {
    final line = lineIndex;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (divider) ...[const SizedBox(height: 20), Divider(color: edge)],
        Wrap(
          spacing: 12,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Semantics(
              expanded: translation,
              child: TextButton(
                onPressed: () => setState(() => translation = !translation),
                child: Text(t('draft.translation')),
              ),
            ),
            if (activeReferences.length > 1)
              LanguagePickerField(
                t: t,
                languageName: this.language,
                label: 'settings.reference_languages',
                pickerTitle: 'settings.reference.choose',
                value: language,
                choices: activeReferences,
                onChanged: changeReference,
                focusNode: studyReferenceFocus,
              ),
          ],
        ),
        if (translation) ...[
          if (object(sentence['translations'])[language] case final String text)
            Text(text, locale: Locale(language))
          else if (selection case final Json selected)
            StudySentenceTranslation(
              key: ValueKey((
                selected['lessonId'],
                selected['revision'],
                line,
                language,
              )),
              fetch: (retryFailed) async => objects(
                await engine.call('sentenceTranslations', {
                  'source': {'kind': 'study', 'selection': selected},
                  'reference': language,
                  'indexes': [line],
                  if (retryFailed) 'retry': true,
                }),
              ).first,
              waitForResult: engine.waitForSentenceResult,
              translate: t,
              prepared: preparedTranslation,
            ),
          if (library!['hasExamples'] == true)
            TextButton(
              onPressed: loadExamples,
              child: Text(t('draft.examples')),
            ),
          if (corpus?.isEmpty == true) label(t('draft.no_examples')),
          for (final example in corpus ?? <Json>[]) ...[
            Text(example['text'] as String),
            TextButton(
              onPressed: () => web.window.open(
                'https://tatoeba.org/en/sentences/show/${example['referenceId']}',
                '_blank',
                'noopener,noreferrer',
              ),
              child: Text(
                "Tatoeba #${example['referenceId']} ${example['referenceContributor']}",
              ),
            ),
          ],
        ],
      ],
    );
  }

  Widget pinnedFocusStripBar(bool compact) {
    final authoritativeLine = lineIndex;
    final bar = ListenableBuilder(
      listenable: passageChanges,
      builder: (context, _) {
        final projected = projectedTyping.value ?? visualCursor(checkpoint!);
        final flash = typingError.value;
        final rejected =
            flash != null &&
            identical(flash.selection, selection) &&
            (flash.session == null ||
                flash.session == checkpoint?['sessionId']) &&
            flash.sentence == projected.sentence &&
            flash.unit == projected.unit;
        final readingCentre = projected.sentence.clamp(0, sentences.length - 1);
        final focusSentence = sentences[readingCentre];
        final focusUnits = objects(focusSentence['units']);
        final focusKeys = [
          for (final (pos, u) in focusUnits.indexed)
            inputKeys(u, readingCentre, pos),
        ];
        final activePos = projected.complete
            ? focusUnits.length
            : projected.unit;
        final activeHint = !projected.complete && activePos < focusUnits.length
            ? inputHint(
                    focusUnits[activePos],
                    focusKeys[activePos],
                    projected.typed,
                  ) ??
                  ''
            : '';
        final stripWindow = TypingSequenceWindow.compute(
          unitKeys: focusKeys,
          activeUnit: activePos,
          typed: projected.typed,
          activeHint: activeHint,
          maxChars: compact ? 6 : 12,
        );
        return Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Expanded(
              child: FocusTypingStrip(
                window: stripWindow,
                compact: compact,
                rejected: rejected,
              ),
            ),
            if (canSpeakAt(authoritativeLine)) ...[
              const SizedBox(width: 10),
              speaker(),
            ],
          ],
        );
      },
    );
    final aligned = !focus && !compact
        ? Row(
            children: [
              Expanded(flex: 185, child: bar),
              const SizedBox(width: 22),
              const Spacer(flex: 100),
            ],
          )
        : bar;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: palette.background,
        border: Border(bottom: BorderSide(color: palette.border)),
      ),
      child: Center(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: focus ? 865 : 1240),
          child: Padding(
            padding: EdgeInsets.fromLTRB(
              compact ? 15 : 28,
              focus ? 4 : (compact ? 10 : 12),
              compact ? 15 : 28,
              compact ? 8 : 10,
            ),
            child: aligned,
          ),
        ),
      ),
    );
  }

  Widget passage(
    bool compact, {
    required bool showSentence,
    required bool canSelectSentence,
  }) {
    final authoritativeLine = lineIndex;
    final authoritativeUnit = unitIndex;
    final skipped = skippedUnits
        .where(
          (point) =>
              point.$1 < authoritativeLine ||
              (point.$1 == authoritativeLine && point.$2 < authoritativeUnit),
        )
        .toSet();
    final translationLanguage = reference;
    final showType = compact || touchTyping;
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          ListenableBuilder(
            listenable: passageChanges,
            builder: (context, _) {
              final projected =
                  projectedTyping.value ?? visualCursor(checkpoint!);
              final flash = typingError.value;
              final cursor = (
                sentence: projected.sentence,
                unit: projected.unit,
                typed: projected.typed,
                complete: projected.complete,
                rejected:
                    flash != null &&
                    identical(flash.selection, selection) &&
                    (flash.session == null ||
                        flash.session == checkpoint?['sessionId']) &&
                    flash.sentence == projected.sentence &&
                    flash.unit == projected.unit,
              );
              final readingCentre = cursor.sentence.clamp(
                0,
                sentences.length - 1,
              );
              final visible = visibleLines(readingCentre).toList();
              final lines = Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  ...visible.indexed.map((row) {
                    final (offset, (index, entry)) = row;
                    final name = dialogueSpeaker(
                      entry['speaker'],
                      offset == 0 ? null : visible[offset - 1].$2['speaker'],
                    );
                    final line = readingLine(
                      index,
                      entry,
                      compact,
                      skipped,
                      cursor,
                    );
                    return Opacity(
                      opacity: !focus || index == readingCentre
                          ? 1
                          : index < readingCentre
                          ? .38
                          : .26,
                      child: name == null
                          ? line
                          : Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [name, line],
                            ),
                    );
                  }),
                ],
              );
              return PassageCaret(
                anchor: passageCaretAnchor,
                position: (cursor.sentence, cursor.unit),
                layout: (
                  selection,
                  checkpoint?['sessionId'],
                  focus,
                  compact,
                  preferences.showFurigana,
                  preferences.showRomajiOnKana,
                  MediaQuery.textScalerOf(context),
                ),
                color: accent,
                child: lines,
              );
            },
          ),
          const SizedBox(height: 10),
          if (focus && peek) ...[
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 440),
              child: card(wordPanel()),
            ),
            const SizedBox(height: 14),
          ],
          if (showType || focus)
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                if (showType)
                  Semantics(
                    identifier: 'study-typing-action',
                    child: action(t('draft.type'), focusStudyInput),
                  ),
                if (focus) ...[
                  action(
                    t('practice.retry_sentence'),
                    () => mutate(null, 'retrySentence'),
                  ),
                  Semantics(
                    expanded: peek,
                    child: action(
                      t('practice.lookup_word'),
                      openFocusLookup,
                      focusNode: lookupFocus,
                    ),
                  ),
                ],
              ],
            ),
          if (!focus && !showSentence && translationLanguage != null)
            studyTranslation(translationLanguage),
          if (!focus && !compact && canSelectSentence)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Semantics(
                selected: showSentence,
                child: action(
                  t('practice.current_sentence'),
                  () => setState(
                    () => tab = showSentence ? 'grammar' : 'sentence',
                  ),
                  highlighted: showSentence,
                ),
              ),
            ),
        ],
      ),
      color: paper,
      padding: EdgeInsets.all(compact ? 14 : 24),
    );
  }

  Widget? annotatedSentence(
    Json sentence,
    String language,
    double fontSize, {
    Set<int> skipped = const {},
  }) {
    final showKana = preferences.showFurigana;
    final showRomaji = preferences.showRomajiOnKana;
    if (language != 'ja' || (!showKana && !showRomaji)) {
      return null;
    }
    final readings = objects(sentence['units']).map(japaneseReading).toList();
    bool annotated(ReadingPart part) =>
        part.kana.isNotEmpty || part.romaji.isNotEmpty;
    if (!readings.any((reading) => annotated(reading.whole))) {
      return null;
    }
    return Semantics(
      label: sentence['text'] as String,
      excludeSemantics: true,
      child: LayoutBuilder(
        builder: (context, constraints) => Wrap(
          spacing: 2,
          runSpacing: 6,
          crossAxisAlignment: WrapCrossAlignment.end,
          children: groupTrailingPunctuationWidgets([
            for (final (index, reading) in readings.indexed)
              (
                text: reading.whole.text,
                widgets: annotated(reading.whole)
                    ? ReadingWord(
                        whole: reading.whole,
                        fragments: reading.fragments,
                        fontSize: fontSize,
                      ).layout(
                        context,
                        constraints.maxWidth,
                        showKana: showKana,
                        showRomaji: showRomaji,
                        showKeyline: false,
                        baseTextStyle: skipped.contains(index)
                            ? skippedUnitStyle
                            : null,
                      )
                    : [
                        Text(
                          reading.whole.text,
                          style: TextStyle(
                            fontSize: fontSize,
                            color: ink,
                          ).merge(
                            skipped.contains(index) ? skippedUnitStyle : null,
                          ),
                          locale: const Locale('ja'),
                        ),
                      ],
              ),
          ]),
        ),
      ),
    );
  }

  Widget studySentencePanel() {
    final line = lineIndex;
    final current = sentences[line];
    final language = reference;
    final origin = (
      'study-sentence',
      (sentence: line, start: 0, end: objects(current['units']).length),
      null,
    );
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(child: title(t('practice.current_sentence'), size: 17)),
              if (canSpeakAt(line)) speaker(),
            ],
          ),
          const SizedBox(height: 4),
          ?dialogueSpeaker(current['speaker']),
          annotatedSentence(current, lesson!['target'] as String, 19) ??
              title(current['text'] as String, size: 19),
          if (language != null) studyTranslation(language, divider: false),
          const SizedBox(height: 12),
          action(
            t('practice.locate_source_sentence'),
            () => showOccurrence(origin),
            focusNode: focusForSourceOpener(origin),
          ),
        ],
      ),
    );
  }

  Widget studyGrammarSource(Json point, int line, int pointIndex) {
    final origin = ('study-grammar', grammarAnchor(point, line), pointIndex);
    return TextButton(
      focusNode: focusForSourceOpener(origin),
      onPressed: () => showOccurrence(origin),
      child: Text(t('practice.locate_source_sentence')),
    );
  }

  Widget studyKanjiComponents(List<String> rows) {
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Divider(color: edge),
          Wrap(
            spacing: 12,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              title(t('practice.kanji_components'), size: 14),
              label(widget.kanjiComponents['source'] as String, size: 12),
            ],
          ),
          const SizedBox(height: 4),
          for (final row in rows) Text(row, locale: const Locale('ja')),
        ],
      ),
    );
  }

  Widget studyKanjiReference(Json selected) {
    final address = (
      packId: library!['packId'] as String?,
      packRevision: library!['packRevision'] as int?,
      selection: selected,
      sentence: lineIndex,
      unit: wordIndex,
    );
    return StudyKanjiReference(
      key: ValueKey(address),
      initialData: _kanjiLookup?.address == address
          ? _kanjiLookup?.result
          : null,
      load: () => _lookupKanji(address),
      translate: t,
    );
  }

  String _wordSpellingKey(String target, String surface, int line) =>
      '$target:$line:${surface.trim()}';

  Future<void> _resolveCurrentWordSpelling(
    String target,
    String surface,
    int line,
    String readingHint,
  ) async {
    final trimmed = surface.trim();
    if (trimmed.isEmpty) return;
    final key = _wordSpellingKey(target, trimmed, line);
    if (wordSpellingLookups[key]?.loading == true) return;
    setState(() {
      wordSpellingLookups[key] = (loading: true, result: null, error: null);
    });
    try {
      final contextSentence = sentence['text'] as String? ?? '';
      final result = object(
        await engine.call('resolveWordSpelling', {
          'language': target,
          'surface': trimmed,
          if (contextSentence.isNotEmpty) 'contextSentence': contextSentence,
          if (readingHint.isNotEmpty) 'readingHint': readingHint,
          if (reference != null && reference!.isNotEmpty)
            'referenceLanguage': reference,
        }),
      );
      if (!mounted) return;
      setState(() {
        wordSpellingLookups[key] = (loading: false, result: result, error: null);
      });
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        wordSpellingLookups[key] = (
          loading: false,
          result: null,
          error: failure.toString(),
        );
      });
    }
  }

  Widget? _wordSpellingSection(
    String target,
    String visible,
    int line,
    String readingHint,
    bool hasLocalDefinitions,
  ) {
    final trimmed = visible.trim();
    if (trimmed.isEmpty) return null;
    final key = _wordSpellingKey(target, trimmed, line);
    final entry = wordSpellingLookups[key];
    final routes = taskRoutingSummary['routes'];
    final routedRemote =
        routes is Map &&
        routes['wordSpelling'] is Map &&
        routes['wordSpelling']['kind'] == 'remote';
    final webLookup = taskRoutingSummary['localAgentWebLookup'] == true;
    if (entry == null && !routedRemote && !webLookup && hasLocalDefinitions) {
      return null;
    }

    if (entry?.loading == true) {
      return Padding(
        padding: const EdgeInsets.only(top: 8),
        child: label(t('llm.word_spelling.resolving'), size: 12.5),
      );
    }
    if (entry?.result case final Json result) {
      final r = result['reading'] as String? ?? '';
      final romaji = result['romaji'] as String? ?? '';
      final pron = result['pronunciation'] as String? ?? '';
      final rawKeys = result['keys'];
      final keys = rawKeys is List
          ? rawKeys
                .map((e) => e.toString())
                .where((e) => e.isNotEmpty)
                .join(' / ')
          : '';
      final gloss = result['gloss'] as String? ?? '';
      final src = result['source'] as String? ?? '';
      final showSource =
          src.isNotEmpty &&
          src != 'local' &&
          src != 'remote' &&
          src != 'cache';
      final meta = [r, romaji, pron].where((v) => v.isNotEmpty).join(' \u00b7 ');
      return Padding(
        padding: const EdgeInsets.only(top: 8),
        child: Container(
          width: double.infinity,
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(
            color: palette.raised,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: edge),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (meta.isNotEmpty)
                Text(
                  meta,
                  style: TextStyle(fontWeight: FontWeight.w600, color: ink),
                ),
              if (keys.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: label(t('practice.typing_hint', {'input': keys}), size: 12.5),
                ),
              if (gloss.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 4),
                  child: Text(gloss, style: TextStyle(color: ink, fontSize: 13.5)),
                ),
              if (showSource)
                Padding(
                  padding: const EdgeInsets.only(top: 4),
                  child: label(
                    t('llm.local_agent.source_badge', {'source': src}),
                    size: 11.5,
                  ),
                ),
            ],
          ),
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (entry?.error case final String err)
            Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: label(err, size: 12, color: palette.error),
            ),
          OutlinedButton(
            onPressed: () => unawaited(
              _resolveCurrentWordSpelling(target, trimmed, line, readingHint),
            ),
            child: Text(t('llm.word_spelling.resolve')),
          ),
        ],
      ),
    );
  }

  Widget wordPanel() {
    final unit = objects(sentence['units'])[wordIndex];
    final visible = unit['text'] as String;
    final target = lesson!['target'] as String;
    final reading = preferences.showWordReading(target)
        ? [
            unit['reading'],
            romanization(unit),
            ...senses.map((sense) => sense['reading']),
          ].whereType<String>().firstWhere(
            (value) => value.isNotEmpty,
            orElse: () => '',
          )
        : '';
    final input =
        target == 'ja' &&
            (!preferences.showFurigana || !preferences.showRomajiOnKana)
        ? inputHint(
            unit,
            inputKeys(unit, lineIndex, wordIndex),
            wordIndex == unitIndex ? checkpoint!['typed'] as String : '',
          )
        : null;
    final contextSense = senses
        .where((sense) => sense['source'] == 'editorial')
        .firstOrNull;
    final dictionary = senses
        .where(
          (sense) =>
              sense['source'] != 'editorial' &&
              (sense['gloss'] != contextSense?['gloss'] ||
                  levelAssignments(sense).isNotEmpty),
        )
        .toList();
    final suggested = contextualWord(lineIndex, wordIndex);
    final definitions = contextSense == null
        ? dictionary
        : [contextSense, if (moreDefinitions) ...dictionary];
    final displayed = suggested == null
        ? definitions
        : definitions
              .where((sense) => !sameSense(sense, suggested.sense))
              .toList();
    final kanjiRows = <String>[];
    if (!focus && target == 'ja') {
      final characters = object(widget.kanjiComponents['characters']);
      for (final rune in visible.runes.toSet()) {
        final character = String.fromCharCode(rune);
        if (characters[character] case final List<dynamic> components) {
          kanjiRows.add('$character = ${components.join(' + ')}');
        }
      }
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Flexible(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  title(visible, size: 25),
                  if (reading.isNotEmpty) label(reading),
                  if (input != null)
                    label(t('practice.typing_hint', {'input': input})),
                ],
              ),
            ),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (canSpeakAt(lineIndex, unit: wordIndex)) speaker(word: true),
                if (focus)
                  IconButton(
                    focusNode: closeLookupFocus,
                    tooltip: t('practice.focus.close_lookup'),
                    color: accent,
                    constraints: const BoxConstraints.tightFor(
                      width: 48,
                      height: 48,
                    ),
                    onPressed: () =>
                        dismissFocusLookup(restoreControl: keyboardFocus),
                    icon: const Icon(Icons.close),
                  ),
              ],
            ),
          ],
        ),
        if (suggested != null)
          modelContext(suggested.note, sense: suggested.sense),
        if (displayed.isEmpty && suggested == null)
          label(t('draft.no_definition'))
        else if (displayed.isNotEmpty)
          ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 245),
            child: ListView(
              shrinkWrap: true,
              children: displayed
                  .map(
                    (sense) => Padding(
                      padding: const EdgeInsets.symmetric(vertical: 5),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Divider(color: edge),
                          Text(sense['gloss'] as String),
                          if (classificationLabels(sense) case final names
                              when names.isNotEmpty)
                            label(names, size: 12),
                          if (sense['source'] != 'editorial')
                            source(sense['source'] as String),
                        ],
                      ),
                    ),
                  )
                  .toList(),
            ),
          ),
        if (contextSense != null && dictionary.isNotEmpty)
          TextButton(
            onPressed: () => setState(() => moreDefinitions = !moreDefinitions),
            child: Text(t('draft.more_definitions')),
          ),
        if (kanjiRows.isNotEmpty) studyKanjiComponents(kanjiRows),
        if (!focus &&
            target == 'ja' &&
            library?['sources']?['kanjidic2'] != null &&
            _ideograph.hasMatch(visible) &&
            selection != null)
          studyKanjiReference(selection!),
        if (!focus && !preferences.enabled('showStudyGrammar'))
          contextualAction(contextualCards.resultFor(contextualRequest())),
        if (_wordSpellingSection(
              target,
              visible,
              lineIndex,
              reading,
              senses.isNotEmpty,
            )
            case final Widget spellingWidget)
          spellingWidget,
        if (!focus && visible.trim().isNotEmpty)
          action(
            t('practice.view_word'),
            showStudyWordDetail,
            focusNode: wordDetailOpenerFocus,
          ),
      ],
    );
  }

  Widget grammarPanel() {
    final line = lineIndex;
    final current = sentence;
    final language = reference;
    final grammar = objects(current['grammar']);
    final contextual = contextualCards.resultFor(contextualRequest());
    final pending = contextual?['state'] == 'pending';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        title(t('practice.grammar.current_sentence'), size: 17),
        const SizedBox(height: 12),
        if (grammar.isEmpty && !pending) label(t('draft.no_grammar')),
        if (grammar.isNotEmpty)
          StudyGrammarList(
            address: (
              selection?['lessonId'],
              selection?['revision'],
              checkpoint?['sessionId'],
              line,
            ),
            content: (current['grammar'], language, contextual?['grammar']),
            position: studyGrammarPosition,
            cards: [
              for (final (pointIndex, point) in grammar.indexed)
                card(
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      title(point['form'] as String, size: 14),
                      const SizedBox(height: 4),
                      Text(
                        object(point['explanation'])[language] as String? ?? '',
                      ),
                      if (levelLabels(point) case final names
                          when names.isNotEmpty)
                        label(names, size: 12),
                      if (grammarContext(contextual, line, pointIndex)
                          case final String note)
                        modelContext(note),
                      const SizedBox(height: 4),
                      label(current['text'] as String, size: 12, color: accent),
                      studyGrammarSource(point, line, pointIndex),
                      TextButton(
                        onPressed: () => showPersonalGrammar(line, pointIndex),
                        child: Text(t('favorites.view_grammar')),
                      ),
                    ],
                  ),
                  color: surface,
                  padding: const EdgeInsets.all(10),
                ),
            ],
          ),
        if (pending)
          Padding(
            padding: EdgeInsets.only(top: grammar.isEmpty ? 0 : 9),
            child: Semantics(
              liveRegion: true,
              child: label(
                t(
                  grammar.isEmpty
                      ? 'practice.grammar.preparing_title'
                      : 'practice.grammar.preparing_more',
                ),
              ),
            ),
          )
        else
          contextualAction(contextual),
      ],
    );
  }

  Widget studyProgress(bool compact) {
    final progress = LinearProgressIndicator(
      value:
          (lineIndex + unitIndex / objects(sentence['units']).length) /
          sentences.length,
      color: accent,
      backgroundColor: edge,
      borderRadius: BorderRadius.circular(3),
    );
    if (focus) return progress;
    return ValueListenableBuilder<int>(
      valueListenable: elapsedDisplay,
      builder: (context, seconds, _) {
        const digits = [FontFeature.tabularFigures()];
        final timer = Text(
          duration(elapsed),
          style: TextStyle(color: dim, fontSize: 12, fontFeatures: digits),
        );
        final sentenceCount = Text(
          t('draft.sentence_counter', {
            'current': lineIndex + 1,
            'total': sentences.length,
          }),
          style: TextStyle(color: dim, fontSize: 12, fontFeatures: digits),
        );
        final showStats = preferences.enabled('stats');
        final rate = pace(elapsed);
        final score = accuracy;
        final errors = {'count': checkpoint!['errors'] as int};
        final stats = <Widget>[
          if (showStats)
            for (final (value, width, description) in [
              (
                rate == null
                    ? t('practice.metrics.pace_unavailable', {'unit': paceUnit})
                    : t('practice.metrics.pace', {
                        'value': rate,
                        'unit': paceUnit,
                      }),
                compact ? 62.0 : 80.0,
                null,
              ),
              (
                score == null
                    ? t('practice.metrics.accuracy_unavailable')
                    : t('draft.accuracy', {'percent': score}),
                compact ? 82.0 : 98.0,
                null,
              ),
              (
                t(
                  compact
                      ? 'practice.metrics.errors_compact'
                      : 'practice.metrics.errors',
                  errors,
                ),
                compact ? 62.0 : 96.0,
                compact ? t('practice.metrics.errors', errors) : null,
              ),
            ])
              ConstrainedBox(
                constraints: BoxConstraints(minWidth: width),
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: palette.panel,
                    border: Border.all(color: edge),
                    borderRadius: BorderRadius.circular(7),
                  ),
                  child: Padding(
                    padding: EdgeInsets.symmetric(
                      horizontal: compact ? 6 : 9,
                      vertical: compact ? 5 : 7,
                    ),
                    child: Text(
                      value,
                      semanticsLabel: description,
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        color: ink,
                        fontSize: 12,
                        fontFeatures: digits,
                      ),
                    ),
                  ),
                ),
              ),
        ];
        if (compact) {
          return Column(
            children: [
              progress,
              const SizedBox(height: 6),
              SizedBox(
                width: double.infinity,
                child: Wrap(
                  alignment: WrapAlignment.spaceBetween,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  spacing: 6,
                  runSpacing: 4,
                  children: [timer, ...stats, sentenceCount],
                ),
              ),
            ],
          );
        }
        final row = Column(
          children: [
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [timer, sentenceCount],
            ),
            const SizedBox(height: 6),
            progress,
          ],
        );
        if (!showStats) return row;
        return Row(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Expanded(flex: 185, child: row),
            const SizedBox(width: 22),
            Expanded(
              flex: 100,
              child: Wrap(
                alignment: WrapAlignment.end,
                spacing: 6,
                runSpacing: 4,
                children: stats,
              ),
            ),
          ],
        );
      },
    );
  }

  Widget studyHeader(bool compact) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Row(
        children: [
          if (!focus)
            IconButton(
              tooltip: t('draft.back_to_library'),
              color: accent,
              onPressed: () => navigate('practice'),
              icon: const Icon(Icons.arrow_back),
            ),
          Expanded(
            child: title(
              lesson!['title'] as String,
              size: compact ? 23 : 30,
              maxLines: focus ? 2 : null,
            ),
          ),
          const SizedBox(width: 6),
          ConstrainedBox(
            constraints: BoxConstraints(maxWidth: compact ? 135 : 220),
            child: action(
              focus
                  ? t(
                      compact
                          ? 'practice.focus.exit'
                          : 'practice.focus.exit_with_shortcut',
                      {'shortcut': 'Esc'},
                    )
                  : t('practice.focus.title'),
              () => switchFocusMode(restoreControl: keyboardFocus),
              highlighted: true,
              focusNode: modeFocus,
            ),
          ),
        ],
      ),
      SizedBox(height: focus ? 12 : 18),
      studyProgress(compact),
    ],
  );

  Widget studyPage(bool compact) {
    if (complete) return portionCompletePage(compact);
    if (focus) {
      return passage(compact, showSentence: false, canSelectSentence: false);
    }
    final words =
        reference != null && (preferences.enabled('showStudyWords') || peek);
    final grammar =
        reference != null && preferences.enabled('showStudyGrammar');
    final tabs = ['sentence', if (words) 'word', if (grammar) 'grammar'];
    final visibleTab = tabs.contains(tab) ? tab : tabs.last;
    final showSentence = visibleTab == 'sentence';
    Widget wordsCard() => card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (peek && !preferences.enabled('showStudyWords'))
            action(
              t('practice.focus.close_lookup'),
              () => setState(() => peek = false),
            ),
          wordPanel(),
        ],
      ),
    );
    final reading = passage(
      compact,
      showSentence: showSentence,
      canSelectSentence: tabs.length > 1,
    );
    final extras = Column(
      children: [
        if (preferences.enabled('summary')) ...[
          const SizedBox(height: 16),
          summaryPanel(),
        ],
        if (!compact)
          Align(
            alignment: Alignment.centerLeft,
            child: Padding(
              padding: const EdgeInsets.only(top: 10),
              child: action(
                t('practice.summary.view_article'),
                openReviewOverview,
              ),
            ),
          ),
        if (library!['canAnalyze'] == true &&
            reference != null &&
            object(sentence['translations'])[reference] != null) ...[
          const SizedBox(height: 14),
          card(
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                action(
                  t(analyzing ? 'draft.analyzing' : 'draft.analyze'),
                  analyzing ? null : generate,
                ),
                if (analysis.isNotEmpty) ...[
                  const SizedBox(height: 12),
                  title(t('draft.analysis'), size: 16),
                  Text(analysis),
                ],
              ],
            ),
          ),
        ],
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        studyHeader(compact),
        const SizedBox(height: 18),
        if (compact) ...[
          MergeSemantics(
            child: Semantics(
              label: t('practice.summary.view_article'),
              child: OutlinedButton(
                style: OutlinedButton.styleFrom(
                  minimumSize: const Size.fromHeight(52),
                  foregroundColor: accent,
                  backgroundColor: palette.panel,
                  side: BorderSide(color: edge),
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(14),
                  ),
                ),
                onPressed: openReviewOverview,
                child: ExcludeSemantics(
                  child: Row(
                    children: [
                      const Icon(Icons.description, size: 20),
                      const SizedBox(width: 10),
                      Expanded(
                        child: label(t('practice.summary.article'), color: ink),
                      ),
                      Text(t('common.view')),
                      const SizedBox(width: 8),
                      const Icon(Icons.chevron_right, size: 18),
                    ],
                  ),
                ),
              ),
            ),
          ),
          const SizedBox(height: 12),
          reading,
          if (tabs.length > 1) ...[
            const SizedBox(height: 12),
            DecoratedBox(
              decoration: BoxDecoration(
                color: palette.panel,
                border: Border.all(color: edge),
                borderRadius: BorderRadius.circular(11),
              ),
              child: Padding(
                padding: const EdgeInsets.all(4),
                child: Row(
                  children: [
                    for (final item in tabs)
                      Expanded(
                        child: Semantics(
                          selected: visibleTab == item,
                          child: TextButton(
                            focusNode: item == 'sentence'
                                ? sentenceTabFocus
                                : null,
                            style: TextButton.styleFrom(
                              minimumSize: const Size(0, 44),
                              foregroundColor: visibleTab == item
                                  ? accent
                                  : dim,
                              backgroundColor: visibleTab == item ? tint : null,
                              shape: RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(8),
                              ),
                            ),
                            onPressed: () {
                              setState(() => tab = item);
                              if (item == 'sentence')
                                sentenceTabFocus.requestFocus();
                            },
                            child: Text(t('practice.${item}_tab')),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ],
          const SizedBox(height: 12),
          if (showSentence)
            studySentencePanel()
          else if (visibleTab == 'word')
            wordsCard()
          else
            card(grammarPanel()),
          extras,
        ] else
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(flex: 185, child: Column(children: [reading, extras])),
              const SizedBox(width: 22),
              Expanded(
                flex: 100,
                child: showSentence
                    ? studySentencePanel()
                    : Column(
                        children: [
                          if (words) wordsCard(),
                          if (words && grammar) const SizedBox(height: 16),
                          if (grammar) card(grammarPanel()),
                        ],
                      ),
              ),
            ],
          ),
        Padding(
          padding: const EdgeInsets.only(top: 14),
          child: articleAttribution(lesson!),
        ),
      ],
    );
  }

  Widget navigation(bool compact) {
    const icons = {
      'practice': Icons.keyboard,
      'discover': Icons.description,
      'favorites': Icons.bookmark_border,
      'resources': Icons.folder,
      'settings': Icons.settings,
    };
    final buttons = icons.entries.map((item) {
      final label = t('nav.${item.key}');
      final selected =
          page == item.key ||
          (page == 'import' && importCaller?.source.page == item.key) ||
          (const [
                'references',
                'shortcuts',
                'daily',
                'backup',
                'analysis-settings',
                'api-profiles',
                'api-profile-editor',
                'model-routing',
                'typing-statistics',
                'feed-settings',
              ].contains(page) &&
              item.key == 'settings');
      final style = TextButton.styleFrom(
        foregroundColor: selected ? accent : dim,
        backgroundColor: selected ? tint : null,
        alignment: compact ? Alignment.center : Alignment.centerLeft,
        minimumSize: const Size(0, 48),
        padding: compact
            ? const EdgeInsets.symmetric(horizontal: 2, vertical: 4)
            : null,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
      );
      if (!compact) {
        return TextButton.icon(
          onPressed: () => navigate(item.key),
          icon: Icon(item.value, size: 20),
          label: Text(label),
          style: style,
        );
      }
      return TextButton(
        onPressed: () => navigate(item.key),
        style: style,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(item.value, size: 18),
            const SizedBox(height: 3),
            Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 12),
            ),
          ],
        ),
      );
    });
    if (compact)
      return DecoratedBox(
        decoration: BoxDecoration(
          color: palette.panel,
          border: Border(top: BorderSide(color: edge)),
        ),
        child: Padding(
          padding: const EdgeInsets.all(7),
          child: Row(
            children: buttons.map((button) => Expanded(child: button)).toList(),
          ),
        ),
      );
    return Container(
      width: 174,
      decoration: BoxDecoration(
        color: palette.panel,
        border: Border(right: BorderSide(color: edge)),
      ),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 23),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Container(
                width: 31,
                height: 31,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: palette.action,
                  borderRadius: BorderRadius.circular(9),
                ),
                child: const Text(
                  'T',
                  style: TextStyle(
                    fontWeight: FontWeight.bold,
                    color: StudyPalette.onAction,
                  ),
                ),
              ),
              const SizedBox(width: 8),
              title('Typologue', size: 17),
            ],
          ),
          const SizedBox(height: 28),
          ...buttons,
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    syncStudyKeyboardCapture();
    web.document.documentElement?.setAttribute(
      'data-theme',
      palette.brightness == Brightness.dark ? 'dark' : 'light',
    );
    return MaterialApp(
      title: 'Typologue',
      debugShowCheckedModeBanner: false,
      builder: (context, child) => Listener(
        onPointerDown: (_) {
          if (studying) lastActivity = watch.elapsedMilliseconds;
        },
        child: child,
      ),
      theme: StudyPalette.lightTheme,
      darkTheme: StudyPalette.darkTheme,
      themeMode: themeMode,
      home: LayoutBuilder(
        builder: (context, constraints) {
          final compact = constraints.maxWidth < 768;
          final drill = mistakeDrill;
          final nextLesson = reviewState.nextLesson;
          passageAnalysis.sync();
          final studyView =
              page == 'practice' &&
              lesson != null &&
              !overview &&
              nextLesson == null &&
              personalEntry == null &&
              drill == null &&
              reviewState.occurrence == null &&
              reviewState.detail == null;
          // Grammar review resolves its anchor after filtering the source rows.
          if (!studyView ||
              !reviewingPassage ||
              reviewState.tab != ReviewTab.grammar) {
            contextualCards.syncReviewNotes(null, const []);
            contextualCards.sync(contextualRequest());
          }
          final reviewView = studyView && reviewingPassage;
          final focusHeader = focus && studying;
          final showPinnedStrip = studyView && !complete && !reviewView;
          final overviewStart =
              personalEntry == null &&
                  drill == null &&
                  library != null &&
                  page != 'portion'
              ? overviewStartAction(nextLesson)
              : null;
          final inlineOverviewStart = compact ? null : overviewStart;
          final previews =
              !compact &&
              page == 'discover' &&
              library != null &&
              !overview &&
              personalEntry == null &&
              drill == null &&
              reviewState.occurrence == null &&
              reviewState.detail == null;
          if (!previews) updateVisibleDiscoverPreview(null);
          final fixedViewport =
              previews ||
              (library != null && (page == 'daily' || page == 'feed-settings'));
          final padding = EdgeInsets.fromLTRB(
            compact ? 15 : 28,
            compact ? 18 : 24,
            compact ? 15 : 28,
            studying && usingIme
                ? 78
                : compact
                ? 18
                : 24,
          );
          final content = personalEntry != null
              ? personalView(compact)
              : drill != null
              ? Align(
                  alignment: Alignment.topLeft,
                  child: MistakeDrill(
                    engine: engine,
                    request: drill.request,
                    language: drill.language,
                    keyboardEntry: drill.keyboard,
                    t: t,
                    onBack: closeMistakes,
                  ),
                )
              : library == null
              ? label(t('draft.loading'))
              : page == 'portion'
              ? portionPreview(context, compact)
              : nextLesson != null
              ? nextCourseOverview(nextLesson, compact, inlineOverviewStart)
              : overview && lesson != null
              ? articleOverview(compact, inlineOverviewStart)
              : reviewState.occurrence != null
              ? reviewOccurrence(reviewState.occurrence!, compact)
              : reviewState.detail != null
              ? reviewWordDetail(reviewState.detail!)
              : reviewView
              ? reviewPage(compact, padding)
              : studyView
              ? Focus(
                  focusNode: practiceFocus,
                  includeSemantics: false,
                  child: studyPage(compact),
                )
              : page == 'discover'
              ? discoverPage(previews)
              : page == 'practice'
              ? lessonList(compact)
              : auxiliary(context, compact);
          final frame = reviewView
              ? content
              : Center(
                  child: ConstrainedBox(
                    constraints: BoxConstraints(maxWidth: focus ? 865 : 1240),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (error.isNotEmpty)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 8),
                            child: label(error, color: palette.error),
                          ),
                        if (fixedViewport)
                          Expanded(child: content)
                        else
                          content,
                      ],
                    ),
                  ),
                );
          return Scaffold(
            bottomNavigationBar: compact && !focus ? navigation(true) : null,
            body: Stack(
              children: [
                Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (!compact && !focus) navigation(false),
                    Expanded(
                      child: reviewView
                          ? frame
                          : fixedViewport
                          ? Padding(padding: padding, child: frame)
                          : Column(
                              crossAxisAlignment: CrossAxisAlignment.stretch,
                              children: [
                                if (focusHeader)
                                  Padding(
                                    padding: padding.copyWith(bottom: 12),
                                    child: studyHeader(compact),
                                  ),
                                if (showPinnedStrip)
                                  pinnedFocusStripBar(compact),
                                Expanded(
                                  child: SingleChildScrollView(
                                    key: overview || nextLesson != null
                                        ? const ValueKey(
                                            'article-overview-scroll',
                                          )
                                        : null,
                                    controller: scroll,
                                    padding: focusHeader || showPinnedStrip
                                        ? padding.copyWith(top: 12)
                                        : padding,
                                    child: frame,
                                  ),
                                ),
                                if (compact && overviewStart != null)
                                  Padding(
                                    padding: const EdgeInsets.fromLTRB(
                                      15,
                                      8,
                                      15,
                                      16,
                                    ),
                                    child: overviewStartButton(
                                      overviewStart,
                                      compact: true,
                                    ),
                                  ),
                              ],
                            ),
                    ),
                  ],
                ),
                if (studying)
                  Positioned(
                    bottom: usingIme ? 12 : 3,
                    left: usingIme ? (compact || focus ? 15 : 205) : 10,
                    right: usingIme ? 15 : null,
                    width: usingIme ? null : 2,
                    height: usingIme ? 50 : 2,
                    child: Opacity(
                      opacity: usingIme ? 1 : 0,
                      alwaysIncludeSemantics: touchTyping,
                      child: ExcludeFocusTraversal(
                        excluding: !usingIme,
                        child: Semantics(
                          identifier: studyTypingFieldId,
                          child: TextField(
                            controller: capture,
                            focusNode: inputFocus,
                            autofillHints: null,
                            enableSuggestions: false,
                            autocorrect: false,
                            decoration: InputDecoration(
                              labelText: t('draft.type'),
                              border: usingIme
                                  ? const OutlineInputBorder()
                                  : null,
                              filled: usingIme,
                            ),
                            onChanged: (value) {
                              lastActivity = watch.elapsedMilliseconds;
                              if (usingIme) return;
                              for (final key in value.split('')) {
                                if (RegExp(r'^[ -~]$').hasMatch(key)) {
                                  mutate(key);
                                }
                              }
                              capture.clear();
                            },
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          );
        },
      ),
    );
  }
}
