import 'dart:async';
import 'dart:convert';

import 'bridge.dart';

class PassageAnalysis {
  PassageAnalysis(this.engine, this.scope, this.onProgress);

  final Engine engine;
  final Json? Function() scope;
  final void Function(int from, int? next) onProgress;

  String? _key;
  Timer? _start;
  int _generation = 0;

  void sync() {
    final request = scope();
    final key = request == null ? null : jsonEncode(request);
    if (key == _key) return;
    cancel();
    if (request == null) return;
    _key = key;
    final generation = _generation;
    // Let the visible sentence request reach the engine first.
    _start = Timer(
      const Duration(milliseconds: 200),
      () => unawaited(_prepare(request, generation)),
    );
  }

  Future<void> _prepare(Json request, int generation) async {
    bool active() => _generation == generation && _key == jsonEncode(scope());

    var position = 0;
    while (active()) {
      final Json progress;
      try {
        progress = object(
          await engine.call('preparePassageAnalysis', {
            ...request,
            'position': position,
          }),
        );
      } catch (failure) {
        if (!active()) return;
        print('Could not prepare passage analysis: $failure');
        if (!isPracticeTransportFailure(failure)) return;
        await engine.waitForSentenceResult(null);
        continue;
      }
      if (!active()) return;
      final next = progress['next'] as int?;
      if (next == null || next > position) onProgress(position, next);
      final cursor = progress['cursor'];
      if (next == null ||
          next < position ||
          (next == position && cursor == null))
        return;
      position = next;
      if (cursor != null) await engine.waitForSentenceResult(cursor);
    }
  }

  void cancel() {
    _generation++;
    _key = null;
    _start?.cancel();
    _start = null;
  }
}
