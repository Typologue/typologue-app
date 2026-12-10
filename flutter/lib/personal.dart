import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'package:flutter/material.dart'; // ignore: deprecated_member_use
import 'package:flutter/services.dart' show LengthLimitingTextInputFormatter;
import 'package:web/web.dart' as web;

import 'bridge.dart';
import 'appearance.dart';
import 'article_overview.dart';
import 'daily_study.dart' show Translate;
import 'levels.dart';
import 'lexical_relations.dart'
    show EnglishDefinitionLinks, EnglishPronunciations, relatedDictionaryTarget;
import 'reading.dart' show dialogueSpeaker;
import 'speaker_button.dart';

typedef PersonalEntry = ({
  String kind,
  Json? target,
  Json? selection,
  String? title,
  Json? incomingRelation,
});

typedef _SourceOpener = ({String anchorId, bool linked});

typedef _PersonalPosition = ({
  double scroll,
  double? listScroll,
  int width,
  bool keyboard,
});

typedef _RelationCaller = ({_PersonalPosition position, int index, bool graph});
typedef _NoteCaller = ({_PersonalPosition position, String opener});

typedef BuildPersonalOverview = Widget Function({
  required bool compact,
  required Json preview,
  required Json? result,
  required List<String> references,
  required FocusNode backFocus,
  required VoidCallback back,
  required void Function(String part) speak,
  required VoidCallback retry,
  required void Function(String reference, String digest) retryTranslation,
});

typedef SpeakPersonalOverview = Future<void> Function(
  Json selection,
  Json preview,
  String part,
  Json? result,
  bool Function() isCurrent,
);

class _PersonalOverview {
  _PersonalOverview({
    required this.selection,
    required this.preview,
    required this.scroll,
    required this.keyboard,
    required this.references,
  });

  final Json selection;
  final Json preview;
  final double scroll;
  final bool keyboard;
  final List<String> references;
  Json? result;
  int analysisRequest = 0;
  bool speakingSummary = false;

  String? summaryText(Json? result) =>
      (result?['summary'] ?? preview['lesson']['summary'])?['text'] as String?;
}

List<Json> dictionaryTags(Json item) => switch (item['classifications']) {
  final Map metadata => objects(metadata['tags']),
  _ => const [],
};

Set<String> dictionaryTagLabels(Json item, String Function(String) translate) {
  final labels = <String>{};
  for (final tag in dictionaryTags(item)) {
    final key = 'review.classification.${tag['value']}';
    final label = translate(key);
    if (label != key) labels.add(label);
  }
  return labels;
}

class WordFormDetails extends StatelessWidget {
  const WordFormDetails({
    super.key,
    required this.form,
    required this.headword,
    required this.reading,
    required this.language,
    required this.t,
    required this.accent,
    this.showReading = true,
    this.legacyKeys = const [],
    this.pronunciation,
  });

  final Map? form;
  final String headword;
  final String? reading;
  final String language;
  final Translate t;
  final Color accent;
  final bool showReading;
  final List<String> legacyKeys;
  final String? pronunciation;

  @override
  Widget build(BuildContext context) {
    final written = form?['form'] as String?;
    final attestedReading = form?['reading'] as String?;
    final contextualReading =
        showReading &&
        attestedReading != null &&
        attestedReading.isNotEmpty &&
        attestedReading != reading &&
        attestedReading != written;
    final hint = form?['typingHint'] as Map?;
    final profile = hint?['profile'] as Map?;
    final keys = form == null
        ? legacyKeys
        : (hint?['keys'] as List? ?? const []).cast<String>();
    final profileLabel = switch (profile?['mode']) {
      'japaneseIme' => 'settings.typing.japanese_ime',
      'direct' when language == 'ja' =>
        profile?['lenient'] == true
            ? 'review.typing_romaji_lenient'
            : 'review.typing_romaji_strict',
      'direct' when language == 'ko' => 'review.typing_korean',
      _ => 'review.typing_keys',
    };
    final noteStyle = Theme.of(context).textTheme.bodySmall
        ?.copyWith(color: StudyPalette.of(context).quiet);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (written != null && (written != headword || contextualReading))
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Wrap(
              spacing: 8,
              children: [
                Text(t('review.word_form', {'form': written})),
                if (contextualReading)
                  Text(attestedReading, locale: Locale(language)),
              ],
            ),
          ),
        if (pronunciation case final String text when !keys.contains(text))
          Text(text, style: TextStyle(color: accent)),
        if (keys.isNotEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (profile != null) Text(t(profileLabel), style: noteStyle),
                Wrap(
                  spacing: 8,
                  runSpacing: 2,
                  children: [
                    for (final key in keys)
                      Text(key, style: TextStyle(color: accent)),
                  ],
                ),
              ],
            ),
          ),
      ],
    );
  }
}

class PersonalScreen extends StatefulWidget {
  const PersonalScreen({
    required this.engine,
    required this.entry,
    required this.t,
    required this.locale,
    required this.compact,
    required this.crossArticleReview,
    required this.scroll,
    required this.accent,
    required this.edge,
    required this.tint,
    required this.onBack,
    required this.onChanged,
    required this.sourceAttribution,
    required this.buildOverview,
    required this.overviewReferences,
    required this.canAnalyzeOverview,
    required this.speakOverview,
    required this.stopOverviewSpeech,
    this.originSessionId,
    this.focusBackOnEntry = false,
    super.key,
  });

  final Engine engine;
  final PersonalEntry entry;
  final Translate t;
  final String locale;
  final bool compact;
  final bool crossArticleReview;
  final ScrollController scroll;
  final Color accent;
  final Color edge;
  final Color tint;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  final Widget Function(Json) sourceAttribution;
  final BuildPersonalOverview buildOverview;
  final List<String> Function(String target) overviewReferences;
  final bool canAnalyzeOverview;
  final SpeakPersonalOverview speakOverview;
  final VoidCallback stopOverviewSpeech;
  final String? originSessionId;
  final bool focusBackOnEntry;

  @override
  State<PersonalScreen> createState() => _PersonalScreenState();
}

class _PersonalScreenState extends State<PersonalScreen> {
  static const filters = {
    'word': 'practice.word_tab',
    'grammar': 'practice.grammar_tab',
    'sentence': 'practice.sentence_tab',
    'notes': 'favorites.notes',
  };
  static const noteFieldId = 'personal-note-field';
  static const noteLimit = 4000;
  static final noteLength = LengthLimitingTextInputFormatter(noteLimit);
  final noteText = TextEditingController();
  late final JSFunction noteInput = captureNoteInput.toJS;
  late final JSFunction beforeNoteInput = restoreBeforeNoteInput.toJS;
  int noteEditorGeneration = 0;
  ({
    web.HTMLTextAreaElement field,
    int generation,
    String previous,
    TextEditingValue value,
  })?
  pendingNoteInput;
  final choicesScroll = ScrollController();
  final entryBackFocus = FocusNode();
  final sourceContentFocus = FocusNode();
  final sourceOpenerFocus = FocusNode();
  final noteOpenerFocus = FocusNode();
  final relationOpenerFocus = FocusNode();
  final sourceOverviewFocus = FocusNode();
  final overviewBackFocus = FocusNode();
  String filter = 'word';
  String scope = 'article';
  String? wordGroup;
  Set<String>? wordGroupOptions = const {};
  String? favoritePartOfSpeech;
  List<String> favoritePartsOfSpeech = const [];
  bool expressionsOnly = false;
  final levelOptions = <String, Map<String, Json>>{};
  final selectedLevels = <String, String>{};
  final formOrderedTabs = <String>{};
  List<Json> choices = [];
  dynamic cursor;
  Json? elementPage;
  Json? target;
  Json? item;
  Json? related;
  final grammarSuggestions = Expando<Json>();
  bool showRelationGraph = false;
  ({bool word, int index})? relationOpener;
  final relationTrail =
      <({Json view, Json incoming, _RelationCaller caller})>[];
  Json? wordRelations;
  final wordTrail =
      <
        ({
          Json target,
          Json incoming,
          _RelationCaller caller,
          Json relations,
          List<Json> occurrences,
          int? occurrenceCursor,
          Json? occurrencePage,
          bool discoveryPending,
          bool discoveryFailed,
        })
      >[];
  List<Json> discovered = [];
  int? occurrenceCursor;
  Json? occurrencePage;
  int discoveryGeneration = 0;
  bool discoveryPending = false;
  bool discoveryFailed = false;
  Json? original;
  Json? sourceTarget;
  String? originalAnchor;
  _SourceOpener? sourceOpener;
  bool sourceOpenedWithKeyboard = false;
  Object? loadingOverview;
  _PersonalOverview? sourceOverview;
  String? noteId;
  String? noteAnchor;
  bool attached = false;
  bool canAttach = false;
  bool editing = false;
  bool busy = true;
  bool mutating = false;
  String? error;
  int selected = 0;
  double sourceScroll = 0;
  double? sourceChoicesScroll;
  _NoteCaller? noteCaller;
  String? restoredNoteOpener;
  web.HTMLAudioElement? audio;
  int speechRequest = 0;

  bool get favoriteList => widget.entry.kind == 'favorites';
  bool get elementList => widget.entry.kind == 'elements';
  String t(String key, [Map<String, Object> values = const {}]) =>
      widget.t(key, values);
  Json? get snapshot =>
      item?['snapshot'] == null ? null : object(item!['snapshot']);
  List<Json> get anchors => objects(item?['anchors'] ?? const []);
  List<Json> get notes => objects(item?['notes'] ?? const []);
  double get offset => widget.scroll.hasClients ? widget.scroll.offset : 0;
  bool get keyboardFocus =>
      FocusManager.instance.highlightMode == FocusHighlightMode.traditional;

  @override
  void initState() {
    super.initState();
    web.document.addEventListener('input', noteInput, true.toJS);
    web.document.addEventListener('beforeinput', beforeNoteInput, true.toJS);
    web.document.addEventListener(
      'compositionstart',
      beforeNoteInput,
      true.toJS,
    );
    busy = false;
    unawaited(
      perform(() async {
        if (favoriteList || elementList) {
          await loadChoices(false);
        } else {
          target = widget.entry.target;
          await loadItem();
          if (mounted && widget.entry.kind == 'note') editNote();
        }
      }).then((_) {
        if (widget.focusBackOnEntry) focusBackAfterLayout();
      }),
    );
  }

  void focusBackAfterLayout() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && entryBackFocus.context?.mounted == true) {
        entryBackFocus.requestFocus();
      }
    });
  }

  @override
  void dispose() {
    if (!mutating) unawaited(discardNoteDraft(widget.engine));
    web.document.removeEventListener('input', noteInput, true.toJS);
    web.document.removeEventListener('beforeinput', beforeNoteInput, true.toJS);
    web.document.removeEventListener(
      'compositionstart',
      beforeNoteInput,
      true.toJS,
    );
    noteText.dispose();
    choicesScroll.dispose();
    entryBackFocus.dispose();
    sourceContentFocus.dispose();
    sourceOpenerFocus.dispose();
    noteOpenerFocus.dispose();
    relationOpenerFocus.dispose();
    sourceOverviewFocus.dispose();
    overviewBackFocus.dispose();
    if (sourceOverview != null) widget.stopOverviewSpeech();
    stopSpeech();
    super.dispose();
  }

  Future<void> perform(Future<void> Function() callback) async {
    if (busy) return;
    setState(() {
      busy = true;
      error = null;
    });
    try {
      await callback();
    } catch (failure) {
      debugPrint(failure.toString());
      final conflict =
          failure.isA<JSObject>() &&
          (failure as JSObject).getProperty<JSAny?>('code'.toJS)?.dartify() ==
              'version_conflict';
      error = conflict ? 'favorites.conflict' : 'draft.error';
      if (conflict && mounted) {
        try {
          await loadItem();
        } catch (reloadFailure) {
          debugPrint(reloadFailure.toString());
        }
      }
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> loadItem({Json? prepared}) async {
    item =
        prepared ??
        (target == null
            ? null
            : object(await widget.engine.call('getPersonalItem', target)));
    wordRelations = null;
    if (item?['lexicalSeed'] case final Map seed) {
      unawaited(loadWordRelations(item!, object(seed)));
    }
    final neighborhood = target != null && snapshot?['kind'] == 'grammar'
        ? await widget.engine.call('listRelatedExpressions', {
            'kind': 'personal',
            'target': target,
          })
        : null;
    related = neighborhood == null ? null : object(neighborhood);
    discoveryGeneration++;
    discovered = [];
    occurrenceCursor = null;
    occurrencePage = null;
    discoveryPending = discoveryFailed = false;
    final value = snapshot;
    final hasLinkedIdentity =
        value?['kind'] == 'grammar' ||
        (value?['kind'] == 'word' && value?['referenceLanguage'] != null);
    if (mounted &&
        widget.crossArticleReview &&
        target != null &&
        hasLinkedIdentity &&
        (favoriteList ||
            widget.entry.kind == 'item' ||
            target?['kind'] == 'dictionary' ||
            scope == 'studied')) {
      unawaited(loadOccurrences());
    }
  }

  Future<void> loadWordRelations(Json card, Json seed) async {
    try {
      final result = await widget.engine.call('listLexicalRelations', seed);
      if (!mounted || !identical(item, card) || result == null) return;
      setState(() => wordRelations = object(result));
    } catch (failure) {
      debugPrint('$failure');
    }
  }

  Future<void> loadOccurrences({bool append = false}) async {
    if (discoveryPending || target == null) return;
    final generation = ++discoveryGeneration;
    setState(() {
      discoveryPending = true;
      discoveryFailed = false;
    });
    try {
      final requestedTarget = target;
      var response = object(
        await widget.engine.call('listPersonalOccurrences', {
          'target': requestedTarget,
          'offset': append ? occurrenceCursor : null,
          if (append) 'pageVersion': occurrencePage?['pageVersion'],
        }),
      );
      if (!mounted || generation != discoveryGeneration) return;
      if (response['reset'] == true) {
        setState(() {
          discovered = [];
          occurrenceCursor = null;
          occurrencePage = response;
        });
        append = false;
        response = object(
          await widget.engine.call('listPersonalOccurrences', {
            'target': requestedTarget,
          }),
        );
        if (!mounted || generation != discoveryGeneration) return;
        if (response['reset'] == true) {
          throw StateError('Studied sources changed during pagination');
        }
      }
      final next = objects(response['items']);
      setState(() {
        discovered = append ? [...discovered, ...next] : next;
        occurrenceCursor = response['next'] as int?;
        occurrencePage = response;
      });
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted && generation == discoveryGeneration)
        setState(() => discoveryFailed = true);
    } finally {
      if (mounted && generation == discoveryGeneration)
        setState(() => discoveryPending = false);
    }
  }

  Future<void> choose(int index) async {
    selected = index;
    final found = choices.elementAtOrNull(index)?['target'];
    target = found == null ? null : object(found);
    if (widget.originSessionId case final String sessionId
        when target?['kind'] == 'word') {
      final origin = widget.entry.selection;
      final selected = object(target!['selection']);
      if (origin?['lessonId'] == selected['lessonId'] &&
          origin?['revision'] == selected['revision'] &&
          origin?['trackId'] == selected['trackId']) {
        target!['sessionId'] = sessionId;
      }
    }
    await loadItem();
  }

  Future<void> loadChoices(bool append, {bool pick = true}) async {
    late List<Json> found;
    if (favoriteList) {
      final level = filter == 'word'
          ? (levelOptions[filter]?[selectedLevels[filter]])
          : null;
      final response = object(
        await widget.engine.call('listSavedItems', {
          'filter': filter,
          'after': append ? cursor : null,
          if (filter == 'word' && favoritePartOfSpeech != null)
            'partOfSpeech': favoritePartOfSpeech,
          if (level != null) 'level': levelQuery(level),
        }),
      );
      if (filter == 'word') {
        favoritePartsOfSpeech = List<String>.from(
          response['partsOfSpeech'] as List? ?? const [],
        );
        final options = {
          for (final entry in objects(response['levelOptions'] ?? const []))
            levelKey(entry): entry,
        };
        if (level != null) options.putIfAbsent(levelKey(level), () => level);
        levelOptions['word'] = options;
      }
      cursor = response['next'];
      found = [
        for (final row in objects(response['items']))
          if (row['snapshot'] != null)
            {
              'target': {'kind': 'saved', 'id': row['id']},
              'label': itemLabel(object(row['snapshot'])),
              'reading': row['snapshot']['reading'],
              'gloss': filter == 'notes'
                  ? (objects(row['notes']).firstOrNull?['text'])
                  : row['snapshot']['gloss'],
              if (filter == 'word')
                'partsOfSpeech': {
                  for (final tag in dictionaryTags(object(row['snapshot'])))
                    if (tag['axis'] == 'partOfSpeech') tag['value'] as String,
                },
            },
      ];
    } else {
      if (!append) {
        choices = [];
        cursor = null;
        elementPage = null;
      }
      final level = levelOptions[filter]?[selectedLevels[filter]];
      final query = {
        'selection': widget.entry.selection,
        'kind': filter,
        'scope': scope,
        if (elementList && formOrderedTabs.contains(filter)) 'order': 'form',
        if (filter == 'word' && wordGroup != null) 'wordGroup': wordGroup,
        if (filter == 'grammar' && expressionsOnly) 'expressionsOnly': true,
        if (level != null) 'level': levelQuery(level),
      };
      var response = object(
        await widget.engine.call('listArticleElements', {
          ...query,
          'offset': append ? cursor : 0,
          if (append) 'pageVersion': elementPage?['pageVersion'],
        }),
      );
      if (!mounted) return;
      if (response['reset'] == true) {
        choices = [];
        cursor = null;
        elementPage = response;
        append = false;
        response = object(
          await widget.engine.call('listArticleElements', {
            ...query,
            'offset': 0,
            'restore': false,
          }),
        );
        if (!mounted) return;
        if (response['reset'] == true) {
          throw StateError('Language elements changed during pagination');
        }
      }
      elementPage = response;
      cursor = response['next'];
      found = objects(response['choices']);
      if (filter == 'word') {
        wordGroupOptions = (response['wordGroupOptions'] as List?)
            ?.whereType<String>()
            .toSet();
      }
      if (response['levelOptions'] case final List options) {
        final levels = {
          for (final entry in objects(options)) levelKey(entry): entry,
        };
        levelOptions[filter] = levels;
        if (!levels.containsKey(selectedLevels[filter]))
          selectedLevels.remove(filter);
      }
    }
    choices = append ? [...choices, ...found] : found;
    if (!append && pick) await choose(0);
  }

  Future<void> mutate(Json edit) async {
    final card = item;
    final requested = target;
    if (card == null || requested == null) return;
    final engine = widget.engine;
    mutating = true;
    try {
      final result = object(
        await engine.call('editPersonalItem', {
          'target': requested,
          'expectedVersion': card['version'],
          'mutationId': newMutationId(),
          ...edit,
        }),
      );
      final draft = result['noteDraftId'] as String?;
      if (requested['kind'] == 'saved' &&
          (requested['noteDraftId'] != null || draft != null)) {
        target = {
          'kind': 'saved',
          'id': requested['id'],
          'noteDraftId': ?draft,
        };
      }
    } finally {
      mutating = false;
      if (!mounted) await discardNoteDraft(engine);
    }
    if (!mounted) return;
    await loadItem();
    if (!mounted) return;
    widget.onChanged();
    if (favoriteList && wordTrail.isEmpty) {
      final id = item?['id'];
      await loadChoices(false, pick: false);
      final index = choices.indexWhere(
        (choice) => choice['target']['id'] == id,
      );
      if (index >= 0) {
        selected = index;
      } else if (!editing) {
        await choose(0);
      }
    }
  }

  Future<bool> discardNoteDraft(Engine engine) async {
    final requested = target;
    final draft = requested?['noteDraftId'] as String?;
    if (draft == null) return false;
    target = {'kind': 'saved', 'id': requested!['id']};
    try {
      await engine.call('discardPersonalNoteDraft', {'noteDraftId': draft});
    } catch (failure) {
      debugPrint(failure.toString());
    }
    return true;
  }

  Json? openNoteAnchor() => anchors
      .where(
        (anchor) =>
            anchor['available'] != false &&
            !notes.any((note) => note['anchorId'] == anchor['id']),
      )
      .firstOrNull;

  web.HTMLTextAreaElement? noteFieldForEvent(web.Event event) {
    if (!editing ||
        busy ||
        !event.isTrusted ||
        (event.isA<web.InputEvent>() &&
            (event as web.InputEvent).isComposing)) {
      return null;
    }
    final target = event.composedPath().toDart.firstOrNull;
    if (target == null || !target.isA<web.HTMLTextAreaElement>()) return null;
    final field = target as web.HTMLTextAreaElement;
    // The semantics identifier keeps native input scoped to this note editor.
    return field.matches(':focus') &&
            field.closest('[flt-semantics-identifier="$noteFieldId"]') != null
        ? field
        : null;
  }

  void captureNoteInput(web.Event event) {
    final field = noteFieldForEvent(event);
    if (field == null) return;
    final previous = noteText.text;
    if (field.value == previous) {
      pendingNoteInput = null;
      return;
    }
    final start = field.selectionStart;
    final end = field.selectionEnd;
    final backward = field.selectionDirection == 'backward';
    final value = noteLength.formatEditUpdate(
      noteText.value,
      TextEditingValue(
        text: field.value,
        selection: TextSelection(
          baseOffset: backward ? end : start,
          extentOffset: backward ? start : end,
        ),
      ),
    );
    if (value.text == previous ||
        !value.selection.isValid ||
        value.selection.end > value.text.length) {
      pendingNoteInput = null;
      return;
    }
    final pending = (
      field: field,
      generation: noteEditorGeneration,
      previous: previous,
      value: value,
    );
    pendingNoteInput = pending;

    // A semantic textarea can receive trusted input before Flutter Web attaches
    // its editing strategy. Activation can then write the old value back into
    // the same textarea. Recover only after observing that actual rollback.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      web.window.requestAnimationFrame(
        ((double _) {
          if (pendingNoteInput == pending) restoreNoteInput();
        }).toJS,
      );
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void restoreBeforeNoteInput(web.Event event) {
    if (noteFieldForEvent(event) == null) return;
    final inputType = event.isA<web.InputEvent>()
        ? (event as web.InputEvent).inputType
        : null;
    if (event.type == 'compositionstart' ||
        inputType == 'historyUndo' ||
        inputType == 'historyRedo') {
      pendingNoteInput = null;
      return;
    }
    restoreNoteInput();
  }

  void restoreNoteInput() {
    final pending = pendingNoteInput;
    if (pending == null) return;
    final field = pending.field;
    if (!mounted ||
        !editing ||
        busy ||
        pending.generation != noteEditorGeneration ||
        !field.isConnected ||
        !field.matches(':focus') ||
        noteText.text != pending.previous) {
      pendingNoteInput = null;
      return;
    }
    if (field.value != pending.previous) return;

    pendingNoteInput = null;
    final selection = pending.value.selection;
    field.value = pending.value.text;
    field.setSelectionRange(
      selection.start,
      selection.end,
      selection.baseOffset > selection.extentOffset ? 'backward' : 'forward',
    );
    setState(() => noteText.value = pending.value);
  }

  void editNote({Json? existing, bool create = false, String? opener}) {
    if (snapshot == null) return;
    final primary = anchors.firstOrNull?['id'] as String?;
    final sentence = snapshot?['kind'] == 'sentence';
    final current = create
        ? null
        : existing ??
              notes.where((note) => note['anchorId'] == null).firstOrNull ??
              (sentence
                  ? notes
                        .where((note) => note['anchorId'] == primary)
                        .firstOrNull
                  : null);
    final unused = openNoteAnchor()?['id'] as String?;
    final existingAnchor = current?['anchorId'] as String?;
    final anchor = create ? unused : existingAnchor ?? primary;
    final caller = opener == null
        ? null
        : (position: personalPosition(), opener: opener);
    setState(() {
      noteCaller = caller;
      noteId = current?['id'] as String?;
      noteAnchor = anchor;
      attached = current != null
          ? current['anchorId'] != null
          : sentence || create;
      canAttach =
          anchor != null &&
          current == null &&
          !create &&
          !sentence &&
          anchors.any(
            (row) => row['id'] == anchor && row['available'] != false,
          ) &&
          !notes.any((note) => note['anchorId'] == anchor);
      noteEditorGeneration++;
      pendingNoteInput = null;
      noteText.text = current?['text'] as String? ?? '';
      editing = true;
    });
    jump();
    if (caller?.position.keyboard == true) focusBackAfterLayout();
  }

  void closeNote() => unawaited(finishNote());

  Future<void> finishNote([Json? edit]) async {
    if (!editing || busy) return;
    final caller = noteCaller;
    final itemId = item?['id'];
    final anchor = attached ? noteAnchor : null;
    final returnWithKeyboard =
        caller?.position.keyboard == true || keyboardFocus;
    await perform(() async {
      if (edit != null) await mutate(edit);
      if (!mounted) return;
      final discarded = await discardNoteDraft(widget.engine);
      if (!mounted) return;
      if (favoriteList &&
          wordTrail.isEmpty &&
          !choices.any((choice) => choice['target']['id'] == itemId)) {
        await choose(0);
      } else if (discarded && widget.entry.kind != 'note') {
        await loadItem();
      }
      if (!mounted) return;
      setState(() {
        editing = false;
        noteCaller = null;
        restoredNoteOpener = returnWithKeyboard && caller != null
            ? noteReturnKey(
                caller.opener,
                sameItem: itemId == item?['id'],
                anchor: anchor,
              )
            : null;
      });
    });
    if (!mounted || editing) return;
    if (widget.entry.kind == 'note') {
      widget.onBack();
    } else if (caller != null) {
      restorePosition(
        caller.position,
        returnWithKeyboard ? noteOpenerFocus : null,
      );
    }
  }

  String noteReturnKey(
    String opener, {
    required bool sameItem,
    required String? anchor,
  }) {
    if (!sameItem) return choices.isEmpty ? 'filter' : 'choice';
    final hasGeneral = notes.any((note) => note['anchorId'] == null);
    if (opener == 'new' && !hasGeneral ||
        opener == 'add' && notes.isNotEmpty && openNoteAnchor() != null ||
        notes.any((note) => note['id'] == opener)) {
      return opener;
    }
    final note = notes.where((note) => note['anchorId'] == anchor).firstOrNull;
    return note?['id'] as String? ?? (hasGeneral ? 'notes' : 'new');
  }

  FocusNode? focusForNoteOpener(String key) =>
      restoredNoteOpener == key ? noteOpenerFocus : null;

  Future<void> saveNote() async {
    if (noteText.text.trim().isEmpty) return;
    await finishNote({
      'action': 'saveNote',
      'text': noteText.text,
      'anchorId': attached ? noteAnchor : null,
    });
  }

  Future<void> deleteNote() async {
    if (noteId != null)
      await finishNote({'action': 'deleteNote', 'noteId': noteId});
  }

  Future<void> showSource(_SourceOpener opener, Json? linkedTarget) async {
    if (busy) return;
    final keyboard = keyboardFocus;
    final previous = offset;
    final previousChoices = choicesScroll.hasClients
        ? choicesScroll.offset
        : null;
    sourceOpener = opener;
    await perform(() async {
      final result = object(
        await widget.engine.call('getPersonalSource', {
          'target': linkedTarget ?? target,
          'anchorId': opener.anchorId,
        }),
      );
      if (!mounted) return;
      stopSpeech();
      setState(() {
        sourceScroll = previous;
        sourceChoicesScroll = previousChoices;
        original = result;
        originalAnchor = opener.anchorId;
        sourceTarget = linkedTarget;
        sourceOpenedWithKeyboard = keyboard;
      });
      jump();
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || !identical(original, result)) return;
        final context = sourceContentFocus.context;
        if (context == null || !context.mounted) return;
        Scrollable.ensureVisible(
          context,
          alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
        );
        if (keyboard) sourceContentFocus.requestFocus();
      });
    });
    if (mounted && original == null && keyboard) {
      restoreSourceCaller(restoreFocus: true);
    }
  }

  void restoreSourceCaller({required bool restoreFocus, double? listOffset}) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || original != null) return;
      if (listOffset != null && choicesScroll.hasClients) {
        choicesScroll.jumpTo(
          listOffset.clamp(0.0, choicesScroll.position.maxScrollExtent),
        );
      }
      if (restoreFocus && sourceOpenerFocus.context?.mounted == true) {
        sourceOpenerFocus.requestFocus();
      }
    });
  }

  Future<void> openSourceOverview() async {
    final source = original;
    final address = source?['selection'];
    if (source?['available'] != true ||
        address is! Map ||
        loadingOverview != null) {
      return;
    }
    final selection = object(address);
    final previous = offset;
    final keyboard = keyboardFocus && sourceOverviewFocus.hasFocus;
    final request = Object();
    bool current() =>
        mounted &&
        identical(source, original) &&
        identical(loadingOverview, request);
    setState(() {
      loadingOverview = request;
      error = null;
    });
    Json preview;
    try {
      preview = object(
        await widget.engine.call('previewArticleOverview', selection),
      );
    } catch (failure) {
      if (current()) {
        debugPrint(failure.toString());
        setState(() {
          loadingOverview = null;
          error = switch (practiceFailureCode(failure)) {
            'revision_changed' ||
            'resource_unavailable' ||
            'not_found' => 'favorites.source_unavailable',
            _ => 'draft.error',
          };
        });
        if (keyboard) restoreSourceOverviewFocus(source);
      }
      return;
    }
    if (!current()) return;
    stopSpeech();
    final overview = _PersonalOverview(
      selection: selection,
      preview: preview,
      scroll: previous,
      keyboard: keyboard,
      references: widget.overviewReferences(
        preview['lesson']['target'] as String,
      ),
    );
    final analyze = widget.canAnalyzeOverview;
    if (analyze) overview.result = {'state': 'pending', 'summary': null};
    setState(() {
      loadingOverview = null;
      sourceOverview = overview;
    });
    jump();
    if (keyboard) overviewBackFocus.requestFocus();
    if (analyze) unawaited(refreshSourceOverview(overview));
  }

  void restoreSourceOverviewFocus(Json? source) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted &&
          identical(source, original) &&
          sourceOverview == null &&
          loadingOverview == null &&
          sourceOverviewFocus.context?.mounted == true) {
        sourceOverviewFocus.requestFocus();
      }
    });
  }

  Future<void> refreshSourceOverview(
    _PersonalOverview overview, {
    bool retry = false,
    SummaryTranslationRetry? retryTranslation,
  }) {
    final request = ++overview.analysisRequest;
    return observeArticleOverview(
      widget.engine,
      overview.selection,
      overview.references,
      isCurrent: () =>
          mounted &&
          identical(sourceOverview, overview) &&
          request == overview.analysisRequest,
      currentResult: () => overview.result,
      onResult: (result) {
        if (overview.speakingSummary &&
            overview.summaryText(overview.result) !=
                overview.summaryText(result)) {
          widget.stopOverviewSpeech();
          overview.speakingSummary = false;
        }
        setState(() => overview.result = result);
      },
      retry: retry,
      retryTranslation: retryTranslation,
    );
  }

  void retrySourceOverview(_PersonalOverview overview) {
    final current = overview.result;
    if (current == null || current['state'] != 'failed') return;
    setState(() => overview.result = {...current, 'state': 'pending'});
    unawaited(refreshSourceOverview(overview, retry: true));
  }

  void retrySourceOverviewTranslation(
    _PersonalOverview overview,
    String reference,
    String digest,
  ) {
    final result = overview.result;
    if (result == null ||
        result['summary']?['digest'] != digest ||
        !overview.references.contains(reference)) {
      return;
    }
    final states = object(result['translationStates'] ?? const {});
    if (states[reference] != 'failed' && states[reference] != 'unavailable') {
      return;
    }
    setState(
      () => overview.result = {
        ...result,
        'state': 'pending',
        'translationStates': {...states, reference: 'pending'},
      },
    );
    unawaited(
      refreshSourceOverview(
        overview,
        retry: true,
        retryTranslation: (reference: reference, digest: digest),
      ),
    );
  }

  void speakSourceOverview(_PersonalOverview overview, String part) {
    final result = overview.result;
    final text = overview.summaryText(result);
    overview.speakingSummary = part == 'summary';
    unawaited(
      widget.speakOverview(
        overview.selection,
        overview.preview,
        part,
        result,
        () =>
            mounted &&
            identical(sourceOverview, overview) &&
            (part != 'summary' ||
                overview.summaryText(overview.result) == text),
      ),
    );
  }

  Future<void> openRelation(Json current, Json link, int index) async {
    final caller = relationCaller(index);
    final response = await widget.engine.call('listRelatedExpressions', {
      'kind': 'construction',
      'entryId': link['construction']['entryId'],
      'trackId': current['trackId'],
      'origin': current['origin'],
    });
    if (!mounted || response == null) return;
    setState(
      () => relationTrail.add((
        view: object(response),
        incoming: link,
        caller: caller,
      )),
    );
    jump();
    if (caller.position.keyboard) focusBackAfterLayout();
  }

  Future<void> openWordRelation(Json link, int index) async {
    final previous = target;
    final track = item?['lexicalSeed']?['trackId'] as String?;
    final relations = wordRelations;
    if (previous == null || track == null || relations == null) return;
    final caller = relationCaller(index);
    final sense = object(link['relatedSense']);
    final origin = previous['selection'] ?? previous['origin'];
    final next = relatedDictionaryTarget(
      track,
      sense,
      origin == null ? null : object(origin),
    );
    final card = object(await widget.engine.call('getPersonalItem', next));
    if (!mounted) return;
    if (card['snapshot'] == null)
      throw StateError('Related word is unavailable');
    stopSpeech();
    wordTrail.add((
      target: previous,
      incoming: link,
      caller: caller,
      relations: relations,
      occurrences: discovered,
      occurrenceCursor: occurrenceCursor,
      occurrencePage: occurrencePage,
      discoveryPending: discoveryPending,
      discoveryFailed: discoveryFailed,
    ));
    target = next;
    await loadItem(prepared: card);
    jump();
    if (caller.position.keyboard) focusBackAfterLayout();
  }

  Future<void> closeWordRelation() async {
    final previous = wordTrail.last;
    final card = object(
      await widget.engine.call('getPersonalItem', previous.target),
    );
    if (!mounted) return;
    stopSpeech();
    wordTrail.removeLast();
    target = previous.target;
    item = card;
    wordRelations = previous.relations;
    discoveryGeneration++;
    discovered = previous.occurrences;
    occurrenceCursor = previous.occurrenceCursor;
    occurrencePage = previous.occurrencePage;
    discoveryPending = false;
    discoveryFailed = previous.discoveryFailed;
    if (previous.discoveryPending) {
      unawaited(loadOccurrences(append: occurrenceCursor != null));
    }
    restoreRelationCaller(previous.caller, word: true);
  }

  Future<void> speak(String? anchor, bool word) async {
    stopSpeech();
    final request = speechRequest;
    final source = original;
    final card = item;
    final noteOpen = editing;
    final requested = sourceTarget ?? target;
    final clip =
        await (anchor == null
                ? widget.engine.call('speakPersonalWord', requested)
                : widget.engine.call('speakPersonalSource', {
                    'target': requested,
                    'anchorId': anchor,
                    'word': word,
                  }))
            as String;
    if (!mounted ||
        request != speechRequest ||
        !identical(original, source) ||
        !identical(item, card) ||
        editing != noteOpen)
      return;
    audio = web.HTMLAudioElement()..src = clip;
    await audio!.play().toDart;
  }

  void stopSpeech() {
    speechRequest++;
    audio?.pause();
  }

  void jump([double top = 0]) =>
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || !widget.scroll.hasClients) return;
        widget.scroll.jumpTo(
          top.clamp(0.0, widget.scroll.position.maxScrollExtent),
        );
      });

  _PersonalPosition personalPosition() => (
    scroll: offset,
    listScroll: choicesScroll.hasClients ? choicesScroll.offset : null,
    width: web.window.innerWidth,
    keyboard: keyboardFocus,
  );

  _RelationCaller relationCaller(int index) =>
      (position: personalPosition(), index: index, graph: showRelationGraph);

  void restoreRelationCaller(_RelationCaller caller, {required bool word}) {
    showRelationGraph = caller.graph;
    final restoreFocus = caller.position.keyboard || keyboardFocus;
    if (restoreFocus) relationOpener = (word: word, index: caller.index);
    restorePosition(caller.position, restoreFocus ? relationOpenerFocus : null);
  }

  void restorePosition(_PersonalPosition position, FocusNode? focus) {
    jump(position.scroll);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (position.listScroll case final double listOffset
          when choicesScroll.hasClients) {
        choicesScroll.jumpTo(
          listOffset.clamp(0.0, choicesScroll.position.maxScrollExtent),
        );
      }
      final opener = focus?.context;
      if (opener?.mounted == true) {
        if (position.width != web.window.innerWidth) {
          unawaited(Scrollable.ensureVisible(opener!, alignment: .5));
        }
        focus!.requestFocus();
      }
    });
  }

  void back() {
    if (sourceOverview case final _PersonalOverview overview) {
      widget.stopOverviewSpeech();
      setState(() => sourceOverview = null);
      jump(overview.scroll);
      if (overview.keyboard || keyboardFocus) {
        restoreSourceOverviewFocus(original);
      }
    } else if (original != null) {
      final restoreFocus = sourceOpenedWithKeyboard || keyboardFocus;
      stopSpeech();
      setState(() {
        original = null;
        originalAnchor = null;
        sourceTarget = null;
        loadingOverview = null;
        error = null;
      });
      jump(sourceScroll);
      restoreSourceCaller(
        restoreFocus: restoreFocus,
        listOffset: sourceChoicesScroll,
      );
    } else if (relationTrail.isNotEmpty) {
      final previous = relationTrail.last;
      setState(() {
        relationTrail.removeLast();
        restoreRelationCaller(previous.caller, word: false);
      });
    } else if (editing) {
      closeNote();
    } else if (wordTrail.isNotEmpty) {
      unawaited(perform(closeWordRelation));
    } else {
      widget.onBack();
    }
  }

  String itemLabel(Json snapshot) {
    final label = snapshot['label'] as String;
    return label.isEmpty ? t('review.original_sentence') : label;
  }

  Widget title(String text, {double size = 22}) => Text(
    text,
    style: TextStyle(fontSize: size, fontWeight: FontWeight.w700),
  );

  Widget heading(String key, {bool hasBack = true, FocusNode? backFocus}) =>
      Padding(
        padding: const EdgeInsets.only(bottom: 17),
        child: Row(
          children: [
            if (hasBack)
              IconButton(
                focusNode: backFocus,
                tooltip: t('common.back'),
                onPressed: busy ? null : back,
                color: widget.accent,
                icon: const Icon(Icons.arrow_back),
              ),
            Expanded(child: title(t(key), size: 28)),
          ],
        ),
      );

  Widget card(
    Widget child, {
    EdgeInsets padding = const EdgeInsets.all(16),
    Color? color,
    double minHeight = 0,
  }) {
    return Container(
      width: double.infinity,
      constraints: BoxConstraints(minHeight: minHeight),
      decoration: BoxDecoration(
        color: color ?? StudyPalette.of(context).panel,
        border: Border.all(color: widget.edge),
        borderRadius: BorderRadius.circular(14),
      ),
      padding: padding,
      child: child,
    );
  }

  Widget button(
    String key,
    VoidCallback? action, {
    bool selected = false,
    bool primary = false,
    bool pill = false,
    bool tab = false,
    FocusNode? focusNode,
  }) {
    final palette = StudyPalette.of(context);
    final style = OutlinedButton.styleFrom(
      minimumSize: const Size(0, 44),
      visualDensity: pill ? VisualDensity.standard : null,
      padding: widget.compact
          ? const EdgeInsets.symmetric(horizontal: 8)
          : null,
      foregroundColor: primary
          ? StudyPalette.onAction
          : (pill || tab) && !selected
          ? palette.ink
          : widget.accent,
      backgroundColor: primary
          ? palette.action
          : selected
          ? widget.tint
          : tab
          ? Colors.transparent
          : palette.panel,
      side: tab
          ? BorderSide.none
          : BorderSide(color: pill && selected ? widget.tint : widget.edge),
      shape: pill
          ? const StadiumBorder()
          : RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
    );
    return OutlinedButton(
      style: style,
      focusNode: focusNode,
      onPressed: busy ? null : action,
      child: Text(t(key)),
    );
  }

  Widget icon(
    String key,
    IconData glyph,
    VoidCallback action, {
    bool selected = false,
    FocusNode? focusNode,
  }) => Semantics(
    selected: selected ? true : null,
    child: IconButton(
      focusNode: focusNode,
      tooltip: t(key),
      color: widget.accent,
      onPressed: busy ? null : action,
      icon: Icon(glyph),
      constraints: const BoxConstraints.tightFor(width: 48, height: 48),
    ),
  );

  Widget overviewCard() {
    final value = snapshot;
    if (value == null) return const SizedBox.shrink();
    final reading = value['reading'] as String?;
    final gloss = value['gloss'] as String?;
    final keys = (value['keys'] as List).cast<String>();
    final evidence = value['evidence'] as Map?;
    final classifications = value['classifications'] as Map?;
    final tags = dictionaryTagLabels(value, t);
    final dictionaryName =
        classifications?['sourceName'] ?? classifications?['source'];
    final dictionaryEdition = classifications?['edition'];
    final sourceEdition = evidence?['edition'];
    final sharedSource =
        dictionaryName != null &&
        evidence?['name'] == dictionaryName &&
        (sourceEdition == null || sourceEdition == dictionaryEdition);
    final dictionaryCitation = {
      dictionaryName,
      dictionaryEdition,
    }.whereType<String>().join(' · ');
    final citation = {
      evidence?['name'],
      sourceEdition ?? (sharedSource ? dictionaryEdition : null),
      evidence?['locator'],
    }.whereType<String>().join(' · ');
    final word = value['kind'] == 'word';
    final occurrence = item?['wordOccurrence'] as Map?;
    final savedForm = value['wordForm'] as Map?;
    final formsByAnchor = {
      if (savedForm != null) savedForm['anchorId']: savedForm['form'],
      if (occurrence != null) occurrence['anchorId']: occurrence['form'],
    };
    final playable = anchors.where((anchor) => anchor['hasAudio'] == true);
    final spoken =
        playable
            .where((anchor) => formsByAnchor.containsKey(anchor['id']))
            .firstOrNull ??
        playable.firstOrNull;
    final dictionaryAudio = word && item?['canSpeakWord'] == true;
    final playableWordForms = item?['playableWordForms'] as Map?;
    final spokenWord = spoken == null
        ? value['label'] as String
        : (playableWordForms?[spoken['id']] ?? formsByAnchor[spoken['id']])
              as String?;
    final favorite = item?['favorite'] == true;
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Wrap(
                  spacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    title(itemLabel(value), size: 25),
                    if (reading != null && reading != value['label'])
                      Text(reading),
                  ],
                ),
              ),
              if (spoken != null || dictionaryAudio)
                SpeakerButton(
                  label: !word
                      ? t('a11y.read_original_sentence')
                      : spokenWord == null
                      ? t('a11y.read_current_word')
                      : t('a11y.read_word', {'word': spokenWord}),
                  color: widget.accent,
                  onPressed: busy
                      ? null
                      : () => perform(
                          () => speak(spoken?['id'] as String?, word),
                        ),
                ),
              icon(
                favorite ? 'favorites.remove' : 'favorites.save',
                favorite ? Icons.bookmark : Icons.bookmark_border,
                () => perform(
                  () => mutate({
                    'action': 'setFavorite',
                    'favorite': !favorite,
                    if (favorite && editing && target?['kind'] == 'saved')
                      'keepForNote': true,
                  }),
                ),
                selected: favorite,
              ),
            ],
          ),
          if (gloss != null)
            Text(
              gloss,
              locale: value['referenceLanguage'] == 'en'
                  ? const Locale('en')
                  : null,
            )
          else if (word && value['referenceLanguage'] == null)
            Text(t('review.no_definition')),
          if (word)
            WordFormDetails(
              form: occurrence ?? savedForm,
              headword: value['label'] as String,
              reading: reading,
              language: value['language'] as String,
              t: t,
              accent: widget.accent,
              legacyKeys: keys,
            ),
          if (tags.isNotEmpty) Text(tags.join(' · ')),
          if (evidence?['url'] case final String url
              when url.startsWith('https://') || url.startsWith('http://'))
            TextButton(
              onPressed: () =>
                  web.window.open(url, '_blank', 'noopener,noreferrer'),
              child: Text(citation),
            )
          else if (citation.isNotEmpty)
            Text(citation, style: Theme.of(context).textTheme.bodySmall),
          if (tags.isNotEmpty && dictionaryCitation.isNotEmpty && !sharedSource)
            Text(
              dictionaryCitation,
              style: Theme.of(context).textTheme.bodySmall,
            ),
          for (final assignment in levelAssignments(value))
            Text(
              levelCitation(assignment, widget.locale, t),
              style: Theme.of(context).textTheme.bodySmall,
            ),
        ],
      ),
    );
  }

  Widget linkedSources([String? only]) {
    final shown = only == null
        ? anchors
        : anchors.where((anchor) => anchor['id'] == only);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (only == null && shown.isNotEmpty) ...[
          title(t('review.source_articles'), size: 17),
          const SizedBox(height: 8),
        ],
        for (final item in shown) sourceRow(item),
      ],
    );
  }

  Widget sourceRow(
    Json item, {
    Json? linkedTarget,
    bool ambiguous = false,
    String? heading,
    String? comparison,
  }) {
    final opener = (
      anchorId: item['id'] as String,
      linked: linkedTarget != null,
    );
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: card(
        ListTile(
          dense: true,
          focusNode: sourceOpener == opener ? sourceOpenerFocus : null,
          title: Text(heading ?? item['title'] as String),
          subtitle: item['available'] == false
              ? Text(t('favorites.source_unavailable'))
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    if (ambiguous) Text(t('favorites.possible_sense')),
                    if (comparison != null) Text(comparison),
                    if (item['excerpt'] case final String excerpt)
                      Text(excerpt),
                  ],
                ),
          trailing: Icon(Icons.chevron_right, color: widget.accent),
          onTap: busy ? null : () => showSource(opener, linkedTarget),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 3),
      ),
    );
  }

  String? coverageNotice(Json? page) {
    if ((page?['omittedSources'] as int? ?? 0) == 0) return null;
    return page?['coverage'] == 'partial'
        ? 'language_elements.coverage_partial'
        : 'language_elements.coverage_absent';
  }

  Widget discoveredSources() => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      title(t('favorites.other_studied_articles'), size: 17),
      const SizedBox(height: 8),
      if (coverageNotice(occurrencePage) case final String notice)
        Semantics(liveRegion: true, child: Text(t(notice))),
      for (final item in discovered)
        sourceRow(
          object(item['anchor']),
          linkedTarget: object(item['target']),
          ambiguous: item['matchKind'] == 'candidate',
        ),
      if (discoveryPending || discoveryFailed)
        Semantics(
          liveRegion: true,
          child: Text(t(discoveryFailed ? 'draft.error' : 'draft.loading')),
        ),
      if (!discoveryPending && (occurrenceCursor != null || discoveryFailed))
        button(
          'favorites.more_sources',
          () => loadOccurrences(append: occurrenceCursor != null),
        ),
    ],
  );

  Widget relatedLinks(Json? neighborhood) {
    final links = objects(neighborhood?['links'] ?? const []);
    if (neighborhood == null ||
        (links.isEmpty && neighborhood['canSuggest'] != true)) {
      return const SizedBox.shrink();
    }
    final graph = showRelationGraph && links.length > 1;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        relationHeading(links.length > 1),
        const SizedBox(height: 8),
        if (graph)
          relationGraph(neighborhood['construction']['form'] as String, [
            for (final (index, link) in links.indexed)
              relationNode(
                link['construction']['form'] as String,
                t('language_elements.relation.${link['kind']}'),
                word: false,
                index: index,
                open: () => openRelation(neighborhood, link, index),
              ),
          ])
        else
          for (final (index, link) in links.indexed)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: card(
                ListTile(
                  dense: true,
                  focusNode: focusForRelation(word: false, index: index),
                  title: Text(link['construction']['form'] as String),
                  subtitle: Text(
                    t('language_elements.relation.${link['kind']}'),
                  ),
                  trailing: Icon(Icons.chevron_right, color: widget.accent),
                  onTap: busy
                      ? null
                      : () => perform(
                          () => openRelation(neighborhood, link, index),
                        ),
                ),
                padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 3),
              ),
            ),
        if (neighborhood['canSuggest'] == true) suggestionList(neighborhood),
      ],
    );
  }

  Future<void> loadGrammarSuggestions(Json neighborhood) async {
    if (grammarSuggestions[neighborhood]?['state'] == 'pending') return;
    final seed = {
      'kind': 'personal',
      'target': object(neighborhood['occurrence'])['target'],
    };
    bool current() =>
        mounted &&
        identical(relationTrail.lastOrNull?.view ?? related, neighborhood);
    setState(() => grammarSuggestions[neighborhood] = {'state': 'pending'});
    try {
      var result = object(
        await widget.engine.call('getRelatedGrammarSuggestions', {
          'seed': seed,
          'prepare': true,
        }),
      );
      while (current() && result['state'] == 'pending') {
        await widget.engine.waitForSentenceResult(result['cursor']);
        if (!current()) break;
        result = object(
          await widget.engine.call('getRelatedGrammarSuggestions', {
            'seed': seed,
          }),
        );
      }
      if (current()) {
        setState(() => grammarSuggestions[neighborhood] = result);
      } else {
        grammarSuggestions[neighborhood] = null;
      }
    } catch (failure) {
      debugPrint('$failure');
      if (current()) {
        setState(() => grammarSuggestions[neighborhood] = {'state': 'failed'});
      } else {
        grammarSuggestions[neighborhood] = null;
      }
    }
  }

  Widget suggestionList(Json neighborhood) {
    final result = grammarSuggestions[neighborhood];
    final rows = objects(result?['suggestions'] ?? const []);
    final state = result?['state'];
    final status = switch (state) {
      'pending' => 'draft.loading',
      'ready' when rows.isEmpty => 'language_elements.suggestions_empty',
      'failed' || 'unavailable' => 'language_elements.suggestions_failed',
      _ => null,
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (rows.isNotEmpty) ...[
          title(t('language_elements.suggestions'), size: 16),
          const SizedBox(height: 8),
          for (final row in rows)
            sourceRow(
              object(row['occurrence']['anchor']),
              linkedTarget: object(row['occurrence']['target']),
              heading: row['construction']['form'] as String,
              comparison: t('language_elements.comparison.${row['kind']}'),
            ),
        ],
        if (status != null) Semantics(liveRegion: true, child: Text(t(status))),
        if (state != 'pending' && state != 'ready')
          button(
            'language_elements.find_suggestions',
            () => loadGrammarSuggestions(neighborhood),
          ),
      ],
    );
  }

  Widget relatedWordLinks(List<Json> links) {
    final root = snapshot?['label'] as String?;
    final allowGraph = links.length > 1 && root != null && root.isNotEmpty;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        relationHeading(allowGraph),
        const SizedBox(height: 8),
        if (allowGraph && showRelationGraph)
          relationGraph(root, [
            for (final (index, link) in links.indexed)
              relationNode(
                link['relatedSense']['headword'] as String,
                t('lexical_relations.${link['kind']}'),
                reading: relatedReading(link),
                word: true,
                index: index,
                open: () => openWordRelation(link, index),
              ),
          ])
        else
          for (final (index, link) in links.indexed)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: card(
                Semantics(
                  button: true,
                  child: ListTile(
                    dense: true,
                    focusNode: focusForRelation(word: true, index: index),
                    title: Text(link['relatedSense']['headword'] as String),
                    subtitle: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(t('lexical_relations.${link['kind']}')),
                        if (relatedReading(link) case final String reading)
                          Text(reading),
                        Text(link['relatedSense']['gloss'] as String),
                      ],
                    ),
                    trailing: Icon(Icons.chevron_right, color: widget.accent),
                    onTap: busy
                        ? null
                        : () => perform(() => openWordRelation(link, index)),
                  ),
                ),
                padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 3),
              ),
            ),
      ],
    );
  }

  String? relatedReading(Json link) {
    final sense = link['relatedSense'];
    final reading = sense['reading'] as String?;
    return reading != null && reading.isNotEmpty && reading != sense['headword']
        ? reading
        : null;
  }

  FocusNode? focusForRelation({required bool word, required int index}) =>
      relationOpener == (word: word, index: index) ? relationOpenerFocus : null;

  Widget relationHeading(bool showLayout) => Wrap(
    spacing: 12,
    runSpacing: 6,
    crossAxisAlignment: WrapCrossAlignment.center,
    children: [
      title(t('language_elements.related_expressions'), size: 17),
      if (showLayout)
        Semantics(
          label: t('language_elements.relationship_view'),
          container: true,
          child: SegmentedButton<bool>(
            showSelectedIcon: false,
            segments: [
              ButtonSegment(
                value: false,
                label: Text(t('language_elements.relationship_list')),
              ),
              ButtonSegment(
                value: true,
                label: Text(t('language_elements.relationship_graph')),
              ),
            ],
            selected: {showRelationGraph},
            onSelectionChanged: busy
                ? null
                : (value) => setState(() => showRelationGraph = value.first),
          ),
        ),
    ],
  );

  Widget relationNode(
    String label,
    String relation, {
    String? reading,
    required bool word,
    required int index,
    required Future<void> Function() open,
  }) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 6),
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 60),
      child: OutlinedButton(
        focusNode: focusForRelation(word: word, index: index),
        style: OutlinedButton.styleFrom(
          alignment: Alignment.centerLeft,
          backgroundColor: Theme.of(context).colorScheme.surface,
          minimumSize: Size.zero,
          padding: const EdgeInsets.symmetric(horizontal: 12),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
          ),
        ),
        onPressed: busy ? null : () => perform(open),
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              title(label, size: 16),
              if (reading != null) Text(reading),
              Text(relation, style: Theme.of(context).textTheme.bodySmall),
            ],
          ),
        ),
      ),
    ),
  );

  Widget relationGraph(String root, List<Widget> leaves) => Semantics(
    container: true,
    label: t('language_elements.relationship_graph_for', {'item': root}),
    child: Column(
      children: [
        DecoratedBox(
          decoration: BoxDecoration(
            color: widget.tint,
            border: Border.all(color: widget.accent),
            borderRadius: BorderRadius.circular(10),
          ),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
            child: title(root, size: 16),
          ),
        ),
        for (var index = 0; index < leaves.length; index += 2)
          IntrinsicHeight(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Expanded(child: leaves[index]),
                CustomPaint(
                  size: const Size(24, 0),
                  painter: _RelationConnector(
                    color: widget.accent,
                    last: index + 2 >= leaves.length,
                    paired: index + 1 < leaves.length,
                  ),
                ),
                Expanded(
                  child:
                      leaves.elementAtOrNull(index + 1) ??
                      const SizedBox.shrink(),
                ),
              ],
            ),
          ),
      ],
    ),
  );

  Widget wordRelationEvidence(Json link) {
    final evidence = link['evidence'] as Map?;
    final citation = [
      evidence?['edition'],
      evidence?['locator'],
    ].whereType<String>().join(' · ');
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(t('lexical_relations.${link['kind']}'), size: 17),
          if (link['relatedSense']?['reading'] case final String reading
              when reading.isNotEmpty && reading != snapshot?['reading'])
            Text(t('lexical_relations.cited_reading', {'reading': reading})),
          if (evidence?['url'] case final String url
              when url.startsWith('https://') || url.startsWith('http://'))
            TextButton(
              onPressed: () =>
                  web.window.open(url, '_blank', 'noopener,noreferrer'),
              child: Text(citation),
            )
          else if (citation.isNotEmpty)
            Text(citation, style: Theme.of(context).textTheme.bodySmall),
        ],
      ),
    );
  }

  Widget evidenceCard(String heading, String explanation, Json evidence) {
    final source = [
      evidence['source'],
      evidence['locator'],
    ].whereType<String>().join(' · ');
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          title(heading, size: 20),
          const SizedBox(height: 6),
          Text(explanation),
          const SizedBox(height: 6),
          if (evidence['url'] case final String url
              when url.startsWith('https://') || url.startsWith('http://'))
            TextButton(
              onPressed: () =>
                  web.window.open(url, '_blank', 'noopener,noreferrer'),
              child: Text(source),
            )
          else
            Text(source, style: TextStyle(fontSize: 13, color: widget.accent)),
        ],
      ),
    );
  }

  Widget relationPage() {
    final current = relationTrail.last;
    final construction = object(current.view['construction']);
    final shown = current.view['occurrence'];
    return ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 760),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          heading(
            'language_elements.related_expressions',
            backFocus: entryBackFocus,
          ),
          evidenceCard(
            construction['form'] as String,
            construction['explanation'] as String,
            object(construction['evidence']),
          ),
          const SizedBox(height: 12),
          evidenceCard(
            t('language_elements.relation.${current.incoming['kind']}'),
            current.incoming['explanation'] as String,
            object(current.incoming['evidence']),
          ),
          if (shown is Map) ...[
            const SizedBox(height: 12),
            title(t('review.source_articles'), size: 17),
            const SizedBox(height: 8),
            sourceRow(
              object(shown['anchor']),
              linkedTarget: object(shown['target']),
            ),
          ],
          const SizedBox(height: 12),
          relatedLinks(current.view),
        ],
      ),
    );
  }

  Widget noteCard() {
    final existing = notes;
    return card(
      Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Focus(
                  focusNode: focusForNoteOpener('notes'),
                  skipTraversal: true,
                  child: title(t('favorites.notes'), size: 17),
                ),
              ),
              if (!existing.any((note) => note['anchorId'] == null))
                icon(
                  'favorites.edit_note',
                  Icons.edit,
                  () => editNote(opener: 'new'),
                  focusNode: focusForNoteOpener('new'),
                ),
            ],
          ),
          for (final note in existing)
            Row(
              children: [
                Expanded(child: Text(note['text'] as String)),
                icon(
                  'favorites.edit_note',
                  Icons.edit,
                  () => editNote(existing: note, opener: note['id'] as String),
                  focusNode: focusForNoteOpener(note['id'] as String),
                ),
              ],
            ),
          if (existing.isNotEmpty && openNoteAnchor() != null)
            button(
              'favorites.add_note',
              () => editNote(create: true, opener: 'add'),
              focusNode: focusForNoteOpener('add'),
            ),
        ],
      ),
    );
  }

  Widget detail({Json? incoming}) {
    final links = objects(wordRelations?['links'] ?? const []);
    final words = links.where((link) => link['relatedSense'] is Map).toList();
    final definitions = objects(
      wordRelations?['englishDefinitions'] ?? const [],
    );
    return Column(
      children: [
        overviewCard(),
        EnglishPronunciations(
          rows: objects(wordRelations?['pronunciations'] ?? const []),
          t: t,
        ),
        if (incoming != null && incoming['kind'] != 'englishDefinition') ...[
          const SizedBox(height: 12),
          wordRelationEvidence(incoming),
        ],
        if (snapshot != null) ...[
          const SizedBox(height: 12),
          linkedSources(),
          if (discovered.isNotEmpty ||
              discoveryPending ||
              discoveryFailed ||
              coverageNotice(occurrencePage) != null) ...[
            const SizedBox(height: 8),
            discoveredSources(),
          ],
          if (related?['canSuggest'] == true ||
              objects(related?['links'] ?? const []).isNotEmpty) ...[
            const SizedBox(height: 8),
            relatedLinks(related),
          ],
          if (definitions.isNotEmpty) ...[
            const SizedBox(height: 8),
            EnglishDefinitionLinks(
              rows: definitions,
              t: t,
              indexOffset: links.length,
              focusNodeFor: (index) =>
                  focusForRelation(word: true, index: index),
              onOpen: busy
                  ? null
                  : (link, index) =>
                        perform(() => openWordRelation(link, index)),
            ),
          ],
          if (words.isNotEmpty) ...[
            const SizedBox(height: 8),
            relatedWordLinks(words),
          ],
          const SizedBox(height: 8),
          noteCard(),
        ],
      ],
    );
  }

  Widget split(Widget left, Widget right, {int first = 2, int second = 3}) {
    if (widget.compact) {
      return Column(children: [left, const SizedBox(height: 14), right]);
    }
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(flex: first, child: left),
        const SizedBox(width: 20),
        Expanded(flex: second, child: right),
      ],
    );
  }

  bool get japaneseElements =>
      (widget.entry.selection?['trackId'] as String?)?.startsWith('ja-') ==
      true;

  bool hasWordGroup(String group, {bool japaneseOnly = false}) =>
      wordGroupOptions?.contains(group) ?? (!japaneseOnly || japaneseElements);

  void selectWordGroup(String? group) {
    if (wordGroup == group) return;
    unawaited(
      perform(() async {
        wordGroup = group;
        await loadChoices(false);
      }),
    );
  }

  Widget wordGroups() {
    return Semantics(
      container: true,
      label: t('language_elements.word_group'),
      child: Wrap(
        spacing: 6,
        runSpacing: 6,
        children: [
          for (final (group, label) in <(String?, String)>[
            (null, 'language_elements.all_words'),
            if (hasWordGroup('noun')) ('noun', 'language_elements.noun'),
            if (hasWordGroup('demonstrative', japaneseOnly: true))
              ('demonstrative', 'language_elements.demonstrative'),
          ])
            Semantics(
              selected: wordGroup == group,
              child: button(
                label,
                () => selectWordGroup(group),
                selected: wordGroup == group,
                pill: true,
              ),
            ),
        ],
      ),
    );
  }

  Widget grammarGroups() => Wrap(
    spacing: 6,
    runSpacing: 6,
    children: [
      for (final (only, label) in const [
        (false, 'language_elements.all_grammar'),
        (true, 'language_elements.fixed_expressions'),
      ])
        Semantics(
          selected: expressionsOnly == only,
          child: button(
            label,
            () {
              if (expressionsOnly == only) return;
              unawaited(
                perform(() async {
                  expressionsOnly = only;
                  await loadChoices(false);
                }),
              );
            },
            selected: expressionsOnly == only,
            pill: true,
          ),
        ),
    ],
  );

  Widget metadataSelect({
    required String label,
    required String? value,
    required List<(String, String)> options,
    required ValueChanged<String> onChanged,
    double maxWidth = 188,
  }) => ConstrainedBox(
    constraints: BoxConstraints(maxWidth: maxWidth),
    child: Semantics(
      container: true,
      label: label,
      child: InputDecorator(
        isEmpty: value == null,
        decoration: InputDecoration(
          isDense: true,
          contentPadding: const EdgeInsets.symmetric(horizontal: 10),
          border: OutlineInputBorder(borderRadius: BorderRadius.circular(9)),
          enabledBorder: OutlineInputBorder(
            borderSide: BorderSide(color: widget.edge),
            borderRadius: BorderRadius.circular(9),
          ),
          filled: true,
          fillColor: StudyPalette.of(context).panel,
        ),
        child: DropdownButtonHideUnderline(
          child: DropdownButton<String>(
            value: value,
            hint: Text(label),
            isExpanded: true,
            itemHeight: null,
            items: [
              for (final (key, text) in options)
                DropdownMenuItem(
                  value: key,
                  child: Text(
                    text,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
            ],
            onChanged: busy
                ? null
                : (value) {
                    if (value != null) onChanged(value);
                  },
          ),
        ),
      ),
    ),
  );

  Widget? extraWordGroups() {
    final options = {
      if (hasWordGroup('verb')) 'verb': 'review.classification.verb',
      if (hasWordGroup('adjective'))
        'adjective': 'review.classification.adjective',
      if (hasWordGroup('verbalNoun', japaneseOnly: true))
        'verbalNoun': 'language_elements.verbal_noun',
      if (hasWordGroup('locationExpression', japaneseOnly: true))
        'locationExpression': 'language_elements.location_expression',
      if (hasWordGroup('placeName'))
        'placeName': 'review.classification.placeName',
    };
    if (options.isEmpty) return null;
    return metadataSelect(
      label: t('language_elements.other_groups'),
      value: options.containsKey(wordGroup) ? wordGroup : null,
      options: [
        ('', t('language_elements.all_words')),
        for (final entry in options.entries) (entry.key, t(entry.value)),
      ],
      onChanged: (value) => selectWordGroup(value.isEmpty ? null : value),
      maxWidth: 152,
    );
  }

  Widget levelFilter(Map<String, Json> levels) {
    final sourcesByScheme = <String, Set<(Object?, Object?)>>{};
    for (final level in levels.values) {
      sourcesByScheme.putIfAbsent(level['scheme'] as String, () => {}).add((
        level['source'],
        level['revision'],
      ));
    }
    String caption(Json level) => [
      levelLabel(level, widget.locale, t),
      if (sourcesByScheme.length > 1)
        t('review.classification.${level['scheme']}'),
      if (sourcesByScheme[level['scheme']]!.length > 1) ...[
        level['sourceName'],
        level['edition'],
      ],
    ].whereType<String>().join(' · ');

    return metadataSelect(
      label: t('language_elements.level'),
      value: selectedLevels[filter] ?? '',
      options: [
        ('', t('language_elements.all_levels')),
        for (final entry in levels.entries) (entry.key, caption(entry.value)),
      ],
      onChanged: (value) {
        if (value == (selectedLevels[filter] ?? '')) return;
        unawaited(
          perform(() async {
            if (value.isEmpty) {
              selectedLevels.remove(filter);
            } else {
              selectedLevels[filter] = value;
            }
            await loadChoices(false);
          }),
        );
      },
    );
  }

  Widget elementOrder() {
    final tab = filter;
    final byForm = formOrderedTabs.contains(tab);
    return metadataSelect(
      label: t('language_elements.order'),
      value: byForm ? 'form' : 'appearance',
      options: [
        ('appearance', t('language_elements.order_appearance')),
        (
          'form',
          t(
            tab == 'word' && japaneseElements
                ? 'language_elements.order_reading'
                : 'language_elements.order_form',
          ),
        ),
      ],
      onChanged: (value) {
        if (byForm == (value == 'form')) return;
        unawaited(
          perform(() async {
            if (value == 'form') {
              formOrderedTabs.add(tab);
            } else {
              formOrderedTabs.remove(tab);
            }
            await loadChoices(false);
          }),
        );
      },
      maxWidth: 138,
    );
  }

  Widget favoriteWordFilters() {
    final parts =
        {
          ...favoritePartsOfSpeech,
          if (favoritePartOfSpeech case final part?) part,
        }.where((part) {
          final key = 'review.classification.$part';
          return t(key) != key;
        }).toList();
    final levels = levelOptions['word'] ?? const <String, Json>{};
    if (parts.isEmpty && levels.isEmpty) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.only(top: 10),
      child: Wrap(
        spacing: 8,
        runSpacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          if (parts.isNotEmpty)
            Semantics(
              container: true,
              label: t('review.classification.partOfSpeech'),
              child: Wrap(
                spacing: 6,
                runSpacing: 6,
                children: [
                  for (final part in [null, ...parts])
                    ChoiceChip(
                      key: ValueKey(part),
                      label: Text(
                        t(
                          part == null
                              ? 'common.all'
                              : 'review.classification.$part',
                        ),
                      ),
                      selected: favoritePartOfSpeech == part,
                      onSelected: (_) {
                        if (part == favoritePartOfSpeech && error == null) {
                          return;
                        }
                        unawaited(
                          perform(() async {
                            favoritePartOfSpeech = part;
                            await loadChoices(false);
                          }),
                        );
                      },
                    ),
                ],
              ),
            ),
          if (levels.isNotEmpty) levelFilter(levels),
        ],
      ),
    );
  }

  Widget list() {
    final notice = elementList ? coverageNotice(elementPage) : null;
    final key = favoriteList ? 'nav.favorites' : 'review.language_elements';
    final levels = levelOptions[filter] ?? const <String, Json>{};
    final otherGroups = elementList && filter == 'word'
        ? extraWordGroups()
        : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        heading(key, hasBack: !favoriteList, backFocus: entryBackFocus),
        if (elementList) ...[
          title(widget.entry.title ?? '', size: 24),
          const SizedBox(height: 10),
        ],
        if (elementList && widget.crossArticleReview) ...[
          Semantics(
            container: true,
            label: t('favorites.scope'),
            child: Wrap(
              spacing: 6,
              runSpacing: 6,
              children: [
                for (final (value, label) in [
                  ('article', 'favorites.current_article'),
                  ('studied', 'favorites.studied_articles'),
                ])
                  Semantics(
                    selected: scope == value,
                    child: button(
                      label,
                      () {
                        if (scope == value) return;
                        unawaited(
                          perform(() async {
                            scope = value;
                            await loadChoices(false);
                          }),
                        );
                      },
                      selected: scope == value,
                      pill: true,
                    ),
                  ),
              ],
            ),
          ),
          const SizedBox(height: 10),
        ],
        card(
          Row(
            children: [
              for (final entry in filters.entries)
                if (favoriteList || entry.key != 'notes')
                  Expanded(
                    child: Semantics(
                      selected: filter == entry.key,
                      child: button(
                        entry.value,
                        () => perform(() async {
                          filter = entry.key;
                          await loadChoices(false);
                        }),
                        selected: filter == entry.key,
                        tab: true,
                        focusNode: filter == entry.key
                            ? focusForNoteOpener('filter')
                            : null,
                      ),
                    ),
                  ),
            ],
          ),
          padding: const EdgeInsets.all(4),
        ),
        if (favoriteList && filter == 'word') favoriteWordFilters(),
        if (elementList && (filter == 'word' || filter == 'grammar')) ...[
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              if (filter == 'word') wordGroups() else grammarGroups(),
              ?otherGroups,
              if (levels.isNotEmpty) levelFilter(levels),
              elementOrder(),
            ],
          ),
        ],
        const SizedBox(height: 15),
        if (notice != null) ...[
          Semantics(liveRegion: true, child: Text(t(notice))),
          if (scope == 'article')
            button(
              'language_elements.restore_current',
              () => perform(() => loadChoices(false)),
            ),
          const SizedBox(height: 8),
        ],
        if (choices.isEmpty && (busy || notice == null))
          Text(
            t(
              busy
                  ? 'draft.loading'
                  : favoriteList &&
                        !(filter == 'word' &&
                            (favoritePartOfSpeech != null ||
                                selectedLevels.containsKey('word')))
                  ? 'favorites.empty'
                  : filter == 'word'
                  ? 'review.no_words'
                  : 'favorites.no_elements',
            ),
          ),
        if (choices.isNotEmpty)
          if (elementList &&
              widget.compact &&
              choices.length == 1 &&
              cursor == null)
            detail()
          else if (elementList)
            split(choiceList(), detail(), first: 3, second: 4)
          else
            split(choiceList(), detail()),
      ],
    );
  }

  Widget? choiceSubtitle(Json choice) {
    final target = object(choice['target']);
    final unresolved = target['kind'] == 'word' && target['sense'] == null;
    final parts = (choice['partsOfSpeech'] as Set<String>? ?? const <String>{})
        .map((part) => 'review.classification.$part')
        .where((key) => t(key) != key)
        .map(t)
        .join(' · ');
    final lines = <String>[
      if (unresolved)
        t('review.no_definition')
      else if (choice['gloss'] case final String gloss)
        gloss,
      if (parts.isNotEmpty) parts,
      if (choice['articleTitle'] case final String article)
        '$article · ${t('history.archive.revision', {'revision': object(target['selection'])['revision'] as int})}',
    ];
    return lines.isEmpty
        ? null
        : Text(lines.join('\n'), maxLines: 3, overflow: TextOverflow.ellipsis);
  }

  Widget choiceList() {
    final rows = Column(
      children: [
        for (final (index, choice) in choices.indexed)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: card(
              ListTile(
                dense: true,
                selected: selected == index,
                focusNode: selected == index
                    ? focusForNoteOpener('choice')
                    : null,
                title: Text(choice['label'] as String),
                subtitle: choiceSubtitle(choice),
                trailing: Icon(
                  Icons.chevron_right,
                  color: elementList ? widget.accent : null,
                ),
                onTap: busy ? null : () => perform(() => choose(index)),
              ),
              padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 2),
            ),
          ),
        if (cursor != null)
          button('favorites.more', () => perform(() => loadChoices(true))),
      ],
    );
    if (widget.compact && choices.length >= 3) {
      return ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 300),
        child: SingleChildScrollView(controller: choicesScroll, child: rows),
      );
    }
    return rows;
  }

  Widget editor() => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      heading('favorites.edit_note', backFocus: entryBackFocus),
      split(
        Column(
          children: [
            overviewCard(),
            if (noteAnchor != null &&
                anchors.any(
                  (row) => row['id'] == noteAnchor && row['available'] != false,
                )) ...[
              const SizedBox(height: 12),
              linkedSources(noteAnchor),
            ],
          ],
        ),
        card(
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Semantics(
                identifier: noteFieldId,
                child: TextField(
                  controller: noteText,
                  maxLength: noteLimit,
                  maxLines: widget.compact ? 4 : 7,
                  enabled: !busy,
                  decoration: InputDecoration(
                    labelText: t('favorites.notes'),
                    border: const OutlineInputBorder(),
                    counterText: '',
                    alignLabelWithHint: true,
                    filled: true,
                    fillColor: StudyPalette.of(context).paper,
                  ),
                  onChanged: (_) => setState(() {}),
                ),
              ),
              if (canAttach)
                CheckboxListTile(
                  contentPadding: EdgeInsets.zero,
                  value: attached,
                  title: Text(t('favorites.note_on_occurrence')),
                  onChanged: busy
                      ? null
                      : (value) => setState(() => attached = value == true),
                ),
              const SizedBox(height: 12),
              noteActions(),
            ],
          ),
        ),
      ),
    ],
  );

  Widget noteActions() {
    final cancel = button('common.cancel', closeNote);
    final save = button(
      'favorites.save_note',
      noteText.text.trim().isEmpty ? null : saveNote,
      primary: true,
    );
    final delete = noteId == null
        ? null
        : button('favorites.delete_note', deleteNote);
    if (!widget.compact) {
      return Align(
        alignment: Alignment.centerRight,
        child: Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [if (delete != null) delete, cancel, save],
        ),
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (delete != null) ...[delete, const SizedBox(height: 8)],
        Row(
          children: [
            Expanded(child: SizedBox(height: 44, child: cancel)),
            const SizedBox(width: 8),
            Expanded(child: SizedBox(height: 44, child: save)),
          ],
        ),
      ],
    );
  }

  Widget focusableSource(Widget content, {Color? background}) => MergeSemantics(
    child: Focus(
      focusNode: sourceContentFocus,
      skipTraversal: true,
      child: ListenableBuilder(
        listenable: sourceContentFocus,
        builder: (_, child) => Container(
          padding: const EdgeInsets.all(8),
          decoration: BoxDecoration(
            color: background,
            borderRadius: BorderRadius.circular(7),
            border: Border.all(
              color: sourceContentFocus.hasFocus
                  ? widget.accent
                  : Colors.transparent,
              width: 2,
            ),
          ),
          child: child,
        ),
        child: content,
      ),
    ),
  );

  Widget sourcePage(Json source) {
    final excerpt = source['excerpt'] as String?;
    final author = source['author'] as String;
    final attribution = source['attribution'];
    final lines = objects(source['context']);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        heading('review.article_source_sentence'),
        title(source['title'] as String, size: 20),
        if (author.isNotEmpty || attribution is Map)
          Wrap(
            spacing: 8,
            runSpacing: 2,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (author.isNotEmpty)
                Text(author, style: const TextStyle(fontSize: 12)),
              if (attribution is Map)
                widget.sourceAttribution(object(attribution)),
            ],
          ),
        const SizedBox(height: 13),
        if (source['available'] == true)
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
                  if (line['highlighted'] == true)
                    Row(
                      children: [
                        Expanded(
                          child: focusableSource(
                            sourceText(line),
                            background: widget.tint,
                          ),
                        ),
                        if (source['hasAudio'] == true)
                          SpeakerButton(
                            label: t('a11y.read_original_sentence'),
                            color: widget.accent,
                            onPressed: busy
                                ? null
                                : () => perform(
                                    () => speak(originalAnchor!, false),
                                  ),
                          ),
                      ],
                    )
                  else
                    Padding(
                      padding: const EdgeInsets.all(8),
                      child: Text(
                        line['text'] as String,
                        style: const TextStyle(fontSize: 18),
                      ),
                    ),
                ],
              ],
            ),
            color: StudyPalette.of(context).paper,
            minHeight: 170,
          )
        else ...[
          focusableSource(Text(t('favorites.source_unavailable'))),
          if (excerpt != null) card(Text(excerpt)),
        ],
        if (source['available'] == true && source['selection'] is Map) ...[
          const SizedBox(height: 12),
          button(
            'review.open_article_overview',
            loadingOverview == null ? openSourceOverview : null,
            focusNode: sourceOverviewFocus,
          ),
        ],
      ],
    );
  }

  Widget sourceText(Json line) {
    const style = TextStyle(fontSize: 18);
    if (line['span'] case [
      final String before,
      final String target,
      final String after,
    ]) {
      return Text.rich(
        TextSpan(
          children: [
            TextSpan(text: before),
            TextSpan(
              text: target,
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            TextSpan(text: after),
          ],
        ),
        style: style,
      );
    }
    return Text(line['text'] as String, style: style);
  }

  @override
  Widget build(BuildContext context) {
    final source = original;
    final overview = sourceOverview;
    final Widget content = overview != null
        ? FocusTraversalGroup(
            policy: WidgetOrderTraversalPolicy(),
            child: widget.buildOverview(
              compact: widget.compact,
              preview: overview.preview,
              result: overview.result,
              references: overview.references,
              backFocus: overviewBackFocus,
              back: back,
              speak: (part) => speakSourceOverview(overview, part),
              retry: () => retrySourceOverview(overview),
              retryTranslation: (reference, digest) =>
                  retrySourceOverviewTranslation(overview, reference, digest),
            ),
          )
        : source != null
        ? FocusTraversalGroup(
            policy: WidgetOrderTraversalPolicy(),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: readingDetailWidth),
              child: sourcePage(source),
            ),
          )
        : relationTrail.isNotEmpty
        ? relationPage()
        : editing
        ? editor()
        : wordTrail.isNotEmpty
        ? Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              heading('practice.word_tab', backFocus: entryBackFocus),
              detail(incoming: wordTrail.last.incoming),
            ],
          )
        : favoriteList || elementList
        ? list()
        : Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              heading(
                filters[snapshot?['kind']] ?? 'nav.favorites',
                backFocus: entryBackFocus,
              ),
              detail(incoming: widget.entry.incomingRelation),
            ],
          );
    final standaloneWord =
        overview == null &&
        source == null &&
        relationTrail.isEmpty &&
        !editing &&
        (wordTrail.isNotEmpty ||
            (!favoriteList &&
                !elementList &&
                (widget.entry.target?['kind'] == 'dictionary' ||
                    snapshot?['kind'] == 'word')));
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (error case final String message)
          Text(
            t(message),
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
        if (standaloneWord)
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: readingDetailWidth),
            child: content,
          )
        else
          content,
      ],
    );
  }
}

class _RelationConnector extends CustomPainter {
  const _RelationConnector({
    required this.color,
    required this.last,
    required this.paired,
  });

  final Color color;
  final bool last;
  final bool paired;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    final paint = Paint()..color = color;
    canvas.drawLine(
      Offset(center.dx, 0),
      Offset(center.dx, last ? center.dy : size.height),
      paint,
    );
    canvas.drawLine(
      Offset(0, center.dy),
      Offset(paired ? size.width : center.dx, center.dy),
      paint,
    );
  }

  @override
  bool shouldRepaint(_RelationConnector oldDelegate) =>
      oldDelegate.color != color ||
      oldDelegate.last != last ||
      oldDelegate.paired != paired;
}
