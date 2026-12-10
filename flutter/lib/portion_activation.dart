part of 'main.dart';

const _portionActivationKey = 'pending-portion-activation-v1';

extension _PortionActivation on _TypologueState {
  Future<void> activateResource([PendingResourceImport? receipt]) async {
    final saved = portionSetup;
    final preview = saved?.preview;
    final data = preview?.data;
    String? pending;
    if (page == 'resources' &&
        saved != null &&
        preview != null &&
        identical(portion, preview) &&
        data != null &&
        preview.bilingual != null) {
      final source = preview.returnSource;
      final discover = discoverPreview;
      final work = activeWork;
      pending = jsonEncode({
        'address': preview.address,
        'parseId': data['parseId'],
        'progressVersion': data['progressVersion'],
        'range': data['range'],
        'windowStart': objects(data['sentences']).first['index'],
        if (saved.anchor case final anchor?)
          'anchor': {'index': anchor.index, 'offset': anchor.offset},
        'reference': preview.bilingual,
        'nextUnread': preview.nextUnread,
        'origin': preview.from,
        'returnScroll': preview.returnScroll,
        'scroll': saved.scroll,
        'keyboard': saved.keyboard,
        ...planOptions(data),
        if (source != null)
          'returnSource': {
            'action': source.action.name,
            'kind': source.kind?.name,
            'id': source.id is String ? source.id : null,
            'revision': source.revision,
            'inPreview': source.inPreview,
          },
        if (preview.from == 'discover')
          'discover': {
            'query': discoverSearch.text,
            'source': discoverSource,
            if (discover != null && discover.kind != _DiscoverKind.feed)
              'preview': {
                'kind': discover.kind.name,
                'id': discover.item['id'],
                'revision': discover.item['revision'],
              },
          },
        if (preview.nextUnread && work != null && complete)
          if (checkpoint?['sessionId'] case final String sessionId)
            'completion': {
              'sessionId': sessionId,
              'characters': work.characters,
              'chapter': work.chapter,
              'libraryScroll': libraryScroll,
            },
      });
      web.window.localStorage.setItem(_portionActivationKey, pending);
    }
    try {
      if (receipt != null) clearResourceImport(receipt.token);
      await engine.command('activate_imported_resource', {});
    } catch (_) {
      if (pending != null &&
          web.window.localStorage.getItem(_portionActivationKey) == pending) {
        web.window.localStorage.removeItem(_portionActivationKey);
      }
      rethrow;
    }
  }

  Future<void> restoreStartupResourceFlow({
    required bool profileRestored,
  }) async {
    if (!await restorePortionActivation(profileRestored: profileRestored)) {
      await restoreResourceImport();
    }
  }

  Future<bool> restorePortionActivation({required bool profileRestored}) async {
    final navigation = libraryNavigation;
    bool current() =>
        mounted &&
        navigation == libraryNavigation &&
        page == 'practice' &&
        selection == null &&
        portion == null &&
        personalEntry == null &&
        mistakeDrill == null &&
        !resourceTransferOpen &&
        storageRoutes.isEmpty;
    try {
      final raw = web.window.localStorage.getItem(_portionActivationKey);
      if (raw == null) return false;
      web.window.localStorage.removeItem(_portionActivationKey);
      if (profileRestored) return false;
      final value = jsonDecode(raw);
      if (value
          case {
            'address': {
              'trackId': final String trackId,
              'workId': final String workId,
              'revision': final int revision,
            },
            'parseId': final String parseId,
            'range': {'start': final int start, 'end': final int end},
            'windowStart': final int windowStart,
            'reference': final String reference,
            'nextUnread': final bool nextUnread,
            'origin': final String from,
            'returnScroll': final num returnScroll,
            'scroll': final num offset,
            'keyboard': final bool keyboard,
            'targetQuantity': final int targetQuantity,
            'targetUnit': final String targetUnit,
            'preferOver': final bool preferOver,
          }
          when current() &&
              (from == 'practice' || from == 'discover') &&
              start >= 0 &&
              end >= start &&
              windowStart >= 0 &&
              returnScroll.isFinite &&
              offset.isFinite) {
        final address = {
          'trackId': trackId,
          'workId': workId,
          'revision': revision,
        };
        final data = await previewWork(address, {
          'parseId': parseId,
          'nextUnread': nextUnread,
          if (start < end) ...{'start': start, 'end': end},
          'windowStart': windowStart,
          'targetQuantity': targetQuantity,
          'targetUnit': targetUnit,
          'preferOver': preferOver,
        });
        if (!current()) return false;
        final range = object(data['range']);
        if (start != range['start'] || end != range['end']) return false;
        final saved = object(value);
        final completion = nextUnread
            ? await restorePortionCompletion(saved['completion'], address)
            : null;
        if (!current()) return false;
        final workTarget = object(data['work'])['target'] as String;
        final references = articleReferences(workTarget);
        final bilingual = references.contains(reference)
            ? reference
            : references.firstOrNull;
        final preview =
            PortionPreviewState(
                address,
                from,
                returnScroll.toDouble(),
                nextUnread: nextUnread,
                returnSource: readPortionCaller(from, saved['returnSource']),
              )
              ..data = data
              ..progressRefreshed =
                  saved['progressVersion'] != null &&
                  saved['progressVersion'] != data['progressVersion']
              ..bilingual = bilingual;
        if (saved['anchor']
            case {'index': final int index, 'offset': final num inset}
            when index >= 0 && inset.isFinite) {
          preview.initialAnchor = (index: index, offset: inset.toDouble());
        }
        changeReview(() {
          if (completion != null) {
            selection = object(completion.study['session']['selection']);
            loadPracticeStudy(completion.study);
            activeWork = (
              address: address,
              characters: completion.characters,
              chapter: completion.chapter,
            );
            libraryScroll = completion.libraryScroll;
          }
          portion = preview;
          page = 'portion';
          portionTarget.text = '${data['targetQuantity']}';
        });
        if (from == 'discover') restorePortionDiscover(saved['discover']);
        restoreScroll(
          offset.toDouble(),
          !keyboard
              ? null
              : bilingual == null
              ? portionReferencesFocus
              : portionBilingualFocus,
        );
        return true;
      }
    } catch (failure) {
      debugPrint(
        'Could not reopen the portion after resource activation: $failure',
      );
    }
    return false;
  }

  LibraryArticleSource? readPortionCaller(String from, Object? value) {
    if (value case {
      'action': final String name,
      'inPreview': final bool inPreview,
    }) {
      final action = _LibraryArticleAction.values
          .where((action) => action.name == name)
          .firstOrNull;
      if (action == null) return null;
      final source = object(value);
      return (
        page: from,
        action: action,
        kind: _DiscoverKind.values
            .where((kind) => kind.name == source['kind'])
            .firstOrNull,
        id: source['id'],
        revision: source['revision'],
        inPreview: inPreview,
      );
    }
    return null;
  }

  void restorePortionDiscover(Object? value) {
    if (value case {
      'query': final String query,
      'source': final String source,
    }) {
      discoverSearch.text = query;
      discoverSource = source;
      if (object(value)['preview']
          case {
            'kind': final String kind,
            'id': final String id,
            'revision': final int revision,
          }
          when kind == 'work' || kind == 'lesson') {
        final candidate =
            objects(library![kind == 'work' ? 'works' : 'lessons'])
                .where(
                  (item) =>
                      item['id'] == id &&
                      item['revision'] == revision &&
                      item['target'] == preferences.target &&
                      item['historical'] != true,
                )
                .firstOrNull;
        if (candidate != null) {
          unawaited(
            selectDiscoverPreview(
              kind == 'work' ? _DiscoverKind.work : _DiscoverKind.lesson,
              candidate,
            ),
          );
        }
      }
    }
  }

  Future<({Json study, int characters, String? chapter, double libraryScroll})?>
  restorePortionCompletion(Object? value, Json address) async {
    if (value
        case {
          'sessionId': final String sessionId,
          'characters': final int characters,
          'libraryScroll': final num back,
        }
        when characters >= 0 && back.isFinite) {
      try {
        final study = object(
          await engine.call('resumePractice', {
            'sessionId': sessionId,
            'trackId': address['trackId'],
          }),
        );
        final session = object(study['session']);
        final checkpoint = object(study['checkpoint']);
        if (session['id'] == sessionId &&
            session['articleId'] == address['workId'] &&
            session['selection']?['revision'] == address['revision'] &&
            checkpoint['sessionId'] == sessionId &&
            checkpoint['complete'] == true) {
          final chapter = object(value)['chapter'];
          return (
            study: study,
            characters: characters,
            chapter: chapter is String ? chapter : null,
            libraryScroll: back.toDouble(),
          );
        }
      } catch (failure) {
        debugPrint('Could not reopen the completed portion: $failure');
      }
    }
    return null;
  }
}
