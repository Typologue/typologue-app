import 'dart:async';
import 'dart:convert';

import 'bridge.dart';

class _ReviewNotes {
  _ReviewNotes(this.selection, this.reference);

  final Json selection;
  final String reference;
  List<int> sentences = [];
  final checked = <int>{};
  final notes = <(int, int), String>{};
  bool loading = false;
}

class ContextualCards {
  ContextualCards(this.engine, this.onChanged);

  final Engine engine;
  final void Function() onChanged;
  String? _key;
  Json? _request;
  Timer? _timer;
  Json? _value;
  int _generation = 0;
  _ReviewNotes? _review;

  Json? resultFor(Json? request) {
    final previous = _request;
    if (request == null || previous == null) return null;
    final selection = request['selection'] as Json;
    final priorSelection = previous['selection'] as Json;
    return selection['trackId'] == priorSelection['trackId'] &&
            selection['lessonId'] == priorSelection['lessonId'] &&
            selection['revision'] == priorSelection['revision'] &&
            request['reference'] == previous['reference'] &&
            request['sentence'] == previous['sentence']
        ? _value
        : null;
  }

  void sync(Json? request) {
    final key = request == null ? null : jsonEncode(request);
    if (key == _key) return;
    final ready = resultFor(request)?['state'] == 'ready';
    _key = key;
    _request = request;
    _start(keepResult: ready);
  }

  void syncReviewNotes(Json? request, List<int> sentences) {
    if (request == null) {
      final review = _review;
      if (review != null) review.sentences = [];
      return;
    }
    final selection = request['selection'] as Json;
    final reference = request['reference'] as String;
    final previous = _review;
    final review =
        previous != null &&
            identical(previous.selection, selection) &&
            previous.reference == reference
        ? previous
        : _ReviewNotes(selection, reference);
    _review = review..sentences = sentences;
    _loadReviewNotes(review);
  }

  void resetReviewNotes() => _review = null;

  String? reviewGrammarNote(int sentence, int point) {
    final review = _review;
    return review == null || review.sentences.isEmpty
        ? null
        : review.notes[(sentence, point)];
  }

  void _loadReviewNotes(_ReviewNotes review) {
    List<int> batch() => review.sentences
        .where((index) => !review.checked.contains(index))
        .take(24)
        .toList();
    if (review.loading || batch().isEmpty) return;
    review.loading = true;
    unawaited(() async {
      var retrying = false;
      try {
        for (
          var indices = batch();
          identical(_review, review) && indices.isNotEmpty;
          indices = batch()
        ) {
          review.checked.addAll(indices);
          final List<Json> rows;
          try {
            rows = objects(
              await engine.call('reviewGrammarNotes', {
                'selection': review.selection,
                'reference': review.reference,
                'sentences': indices,
              }),
            );
          } catch (failure) {
            review.checked.removeAll(indices);
            if (!identical(_review, review) || review.sentences.isEmpty) return;
            if (retrying || !isPracticeTransportFailure(failure)) rethrow;
            retrying = true;
            await Future<void>.delayed(const Duration(milliseconds: 250));
            continue;
          }
          retrying = false;
          if (!identical(_review, review)) return;
          for (final row in rows) {
            for (final entry in objects(row['notes'])) {
              review.notes[(row['index'] as int, entry['point'] as int)] =
                  entry['note'] as String;
            }
          }
          if (review.sentences.isNotEmpty && rows.isNotEmpty) onChanged();
        }
      } catch (failure) {
        print('Review grammar notes could not be loaded: $failure');
      } finally {
        review.loading = false;
      }
    }());
  }

  void retry() {
    final request = _request;
    if (request == null || _value?['state'] == 'pending') return;
    _start(retry: true, prepare: request['schedule'] != true);
    onChanged();
  }

  void refreshPrepared(
    Json selection,
    List<String> references,
    int from,
    int until,
  ) {
    final review = _review;
    if (review != null && identical(selection, review.selection)) {
      final reference = references.indexOf(review.reference);
      if (reference >= 0) {
        for (final sentence in review.sentences) {
          final position = (sentence * references.length + reference) * 2 + 1;
          if (position >= from && position < until)
            review.checked.remove(sentence);
        }
        _loadReviewNotes(review);
      }
    }
    final request = _request;
    final state = _value?['state'];
    if (request == null ||
        jsonEncode(request['selection']) != jsonEncode(selection) ||
        state == 'pending' ||
        state == 'ready')
      return;
    final index = references.indexOf(request['reference'] as String);
    if (index < 0) return;
    final position =
        (request['sentence'] as int) * references.length * 2 + index * 2 + 1;
    if (position >= from && position < until) _start(readCache: true);
  }

  void _start({
    bool retry = false,
    bool prepare = false,
    bool keepResult = false,
    bool readCache = false,
  }) {
    _timer?.cancel();
    if (!keepResult && !readCache) {
      _value = retry ? {...?_value, 'state': 'pending'} : null;
    }
    final generation = ++_generation;
    final request = _request;
    if (request == null) return;

    final review = _review;
    final reviewScope =
        review != null &&
            identical(review.selection, request['selection']) &&
            review.reference == request['reference']
        ? review
        : null;
    bool watching() =>
        generation == _generation ||
        (prepare && reviewScope != null && identical(_review, reviewScope));
    Future<void> refresh(bool retry) async {
      try {
        while (watching()) {
          final rows = objects(
            await engine.call('contextualSentenceCards', {
              ...request,
              if (readCache) 'schedule': false,
              'lookahead': !readCache && request['schedule'] == true ? 1 : 0,
              if (prepare) 'prepare': true,
              'retry': retry,
            }),
          );
          retry = false;
          final result = rows.firstOrNull;
          if (!watching() ||
              result == null ||
              result['index'] != request['sentence'])
            return;
          var notesChanged = false;
          if (result['state'] == 'ready' &&
              reviewScope != null &&
              identical(_review, reviewScope)) {
            for (final point in objects(result['grammar'])) {
              if (point['note'] case final String note) {
                final key = (result['index'] as int, point['point'] as int);
                if (reviewScope.notes[key] != note) notesChanged = true;
                reviewScope.notes[key] = note;
              }
            }
          }
          if (generation == _generation &&
              (result['state'] != 'pending' || _value?['state'] != 'pending')) {
            _value = result;
            onChanged();
          } else if (notesChanged && reviewScope!.sentences.isNotEmpty) {
            onChanged();
          }
          if (result['state'] != 'pending') return;
          await engine.waitForSentenceResult(result['cursor']);
        }
      } catch (failure) {
        if (generation == _generation) {
          print('Local sentence analysis could not be loaded: $failure');
          if (_value?['state'] == 'pending') {
            _value = {...?_value, 'state': 'failed'};
            onChanged();
          }
        }
      }
    }

    if (retry) {
      unawaited(refresh(true));
    } else {
      _timer = Timer(const Duration(milliseconds: 60), () => refresh(false));
    }
  }

  void dispose() {
    _generation++;
    _timer?.cancel();
    resetReviewNotes();
  }
}
