import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:math';

@JS('__TAURI__.core.invoke')
external JSPromise<JSAny?> _invoke(JSString command, JSAny? arguments);

@JS('typologueSetStudyKeyboardCapture')
external void setStudyKeyboardCapture(bool enabled);

@JS('typologueSetIosStudyKeyboardCapture')
external void setIosStudyKeyboardCapture(bool enabled);

@JS('typologueAllowIosStudyKeyboard')
external void allowIosStudyKeyboard();

typedef Json = Map<String, dynamic>;

Json object(dynamic value) => Map<String, dynamic>.from(value as Map);
List<Json> objects(dynamic value) => (value as List).map(object).toList();

String newMutationId() {
  final random = Random.secure();
  return List.generate(
    16,
    (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
  ).join();
}

bool isPracticeTransportFailure(Object failure) {
  if (!failure.isA<JSObject>()) return false;
  final error = failure as JSObject;
  final code = error.getProperty<JSAny?>('code'.toJS)?.dartify();
  if (code is String) {
    return (code == 'connection_lost' || code == 'engine_unavailable') &&
        error.getProperty<JSAny?>('retryable'.toJS)?.dartify() == true;
  }
  return error.instanceOfString('Error') ||
      error.instanceOfString('DOMException');
}

bool _isPracticeSessionConflict(Object failure) {
  final code = practiceFailureCode(failure);
  return code == 'version_conflict' ||
      code == 'not_found' ||
      code == 'resource_unavailable';
}

String? practiceFailureCode(Object failure) {
  if (!failure.isA<JSObject>()) return null;
  final code = (failure as JSObject)
      .getProperty<JSAny?>('code'.toJS)
      ?.dartify();
  return code is String ? code : null;
}

class Engine {
  Future<dynamic> call(String operation, [Json? payload]) async {
    final request = <String, dynamic>{'operation': operation};
    if (payload != null) request['payload'] = payload;
    return command('engine', {'request': request});
  }

  Future<dynamic> command(String name, Json payload) async {
    final response = await _invoke(name.toJS, payload.jsify()).toDart;
    return response.dartify();
  }

  Future<Json> lookupKanji(Json selection, int sentence, int unit) async =>
      object(
        await call('lookupKanji', {
          'selection': selection,
          'sentence': sentence,
          'unit': unit,
        }),
      );

  Future<void> waitForSentenceResult(dynamic cursor) async {
    if (cursor is Map) {
      try {
        await call('waitForAnalysis', object(cursor));
        return;
      } catch (failure) {
        print('Could not wait for sentence analysis: $failure');
      }
    }
    await Future<void>.delayed(const Duration(milliseconds: 850));
  }

  Future<Json> practiceMutation(
    String operation,
    Json payload, {
    String? sessionId,
    required bool Function() current,
  }) {
    final request = {
      ...payload,
      if (sessionId != null) ...{
        'sessionId': sessionId,
        'mutationId': newMutationId(),
      },
    };
    return _callPractice(operation, request, current);
  }

  Future<Json> savePracticeStatus(
    Json selection,
    Json checkpoint,
    String planId,
    String requestedStatus,
    int elapsedMs,
    bool Function() current,
  ) => practiceMutation(
    'savePracticeProgress',
    {
      'selection': selection,
      'expectedVersion': checkpoint['sequence'],
      'planId': planId,
      'requestedStatus': requestedStatus,
      'elapsedMs': elapsedMs,
      'checkpoint': {
        'sentence': checkpoint['sentence'],
        'unit': checkpoint['unit'],
        'typed': checkpoint['typed'],
        'complete': checkpoint['complete'],
      },
      'completed': [],
      'tailMistakes': 0,
      'acceptedDelta': 0,
      'errorDelta': 0,
      'lastRejected': false,
    },
    sessionId: checkpoint['sessionId'] as String,
    current: current,
  );

  Future<Json> beginPractice(
    Json selection,
    Json profile,
    bool Function() current, {
    String? parseId,
    Json? replace,
  }) => _callPractice('beginPractice', {
    'selection': selection,
    'sessionId': newMutationId(),
    'inputProfile': profile,
    'parseId': ?parseId,
    'replace': ?replace,
  }, current);

  Future<Json?> openPracticeSelection(
    Json selection,
    Json profile, {
    required bool managed,
    required bool Function() current,
    String? sessionId,
    String? articleId,
  }) async {
    if (managed) {
      try {
        if (sessionId == null && articleId != null) {
          String? cursor;
          do {
            final page = object(
              await call('listPracticeSessions', {
                'articleId': articleId,
                'limit': 50,
                'cursor': ?cursor,
              }),
            );
            if (!current()) return null;
            final matching = objects(page['sessions'])
                .where(
                  (item) =>
                      item['current'] == true &&
                      item['selection']?['lessonId'] == selection['lessonId'] &&
                      item['selection']?['revision'] == selection['revision'],
                )
                .firstOrNull;
            sessionId = matching?['id'] as String?;
            cursor = page['nextCursor'] as String?;
          } while (sessionId == null && cursor != null);
        }
        final result = sessionId == null
            ? await beginPractice(selection, profile, current)
            : object(
                await call('resumePractice', {
                  'sessionId': sessionId,
                  'trackId': selection['trackId'],
                }),
              );
        if (!current()) return null;
        if (result['session']?['current'] != false) return result;
      } catch (failure) {
        if (!current()) return null;
        if (!_isPracticeSessionConflict(failure)) rethrow;
      }
    }
    if (!current()) return null;
    return object(
      await call('configurePractice', {
        'selection': selection,
        'inputProfile': profile,
      }),
    );
  }

  Future<Json> _callPractice(
    String operation,
    Json request,
    bool Function() current,
  ) async {
    try {
      return object(await call(operation, request));
    } catch (failure) {
      if (request['sessionId'] == null ||
          !current() ||
          !isPracticeTransportFailure(failure)) {
        rethrow;
      }
      return object(await call(operation, request));
    }
  }
}
