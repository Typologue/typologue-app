import 'dart:convert';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'package:web/web.dart' as web;

import 'bridge.dart';

const _storageKey = 'pending-resource-import-v1';

class PendingResourceImport {
  const PendingResourceImport({
    required this.token,
    required this.filename,
    required this.sourceBytes,
    required this.deleteOriginal,
  });

  final String token;
  final String filename;
  final int sourceBytes;
  final bool deleteOriginal;
}

typedef RecoveredResourceImport = ({
  PendingResourceImport pending,
  Json installed,
});

bool resourceImportRunning(Json installed, Json? snapshot) {
  return objects(snapshot?['entries'] ?? const []).any((entry) {
    if (installed['releaseId'] != null) {
      return entry['id'] == installed['releaseId'] &&
          object(entry['modelRelease'] ?? const {})['running'] == true;
    }
    final release = object(entry['release'] ?? const {});
    return release['origin'] == 'installed' &&
        release['running'] == true &&
        release['packId'] == installed['packId'] &&
        release['revision'] == installed['revision'];
  });
}

PendingResourceImport? readPendingResourceImport() {
  try {
    final stored = web.window.localStorage.getItem(_storageKey);
    if (stored == null) return null;
    if (jsonDecode(stored)
        case {
          'token': final String token,
          'filename': final String filename,
          'sourceBytes': final int sourceBytes,
          'deleteOriginal': final bool deleteOriginal,
        }
        when token.isNotEmpty && filename.isNotEmpty && sourceBytes >= 0) {
      return PendingResourceImport(
        token: token,
        filename: filename,
        sourceBytes: sourceBytes,
        deleteOriginal: deleteOriginal,
      );
    }
  } catch (failure) {
    web.console.error(failure.toString().toJS);
  }
  return null;
}

void rememberResourceImport(PendingResourceImport pending) {
  try {
    web.window.localStorage.setItem(
      _storageKey,
      jsonEncode({
        'token': pending.token,
        'filename': pending.filename,
        'sourceBytes': pending.sourceBytes,
        'deleteOriginal': pending.deleteOriginal,
      }),
    );
  } catch (failure) {
    web.console.error(failure.toString().toJS);
  }
}

void clearResourceImport(String token) {
  try {
    if (readPendingResourceImport()?.token == token) {
      web.window.localStorage.removeItem(_storageKey);
    }
  } catch (failure) {
    web.console.error(failure.toString().toJS);
  }
}

Future<Json?> recoverResourceImport(
  Engine engine,
  PendingResourceImport pending,
  bool Function() current, {
  bool retryBusy = false,
}) async {
  bool stillPending() =>
      current() && readPendingResourceImport()?.token == pending.token;
  final attempts = retryBusy ? 120 : 1;
  for (var attempt = 0; attempt < attempts && stillPending(); attempt++) {
    try {
      final result = await engine.call('getResourceImportResult', {
        'token': pending.token,
      });
      if (!stillPending()) return null;
      if (result != null) return object(result);
      clearResourceImport(pending.token);
      return null;
    } catch (failure) {
      final busy =
          failure.isA<JSObject>() &&
          (failure as JSObject).getProperty<JSAny?>('code'.toJS)?.dartify() ==
              'busy';
      if (!busy) {
        web.console.error(failure.toString().toJS);
        return null;
      }
      if (attempt + 1 < attempts && stillPending()) {
        await Future<void>.delayed(const Duration(seconds: 1));
      }
    }
  }
  return null;
}
