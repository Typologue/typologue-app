import 'dart:js_interop';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'bridge.dart';
import 'daily_study.dart' show Translate;
import 'resource_releases.dart' show ResourceSummary, releaseLabels;
import 'speaker_button.dart';

class ResourceDetails extends StatefulWidget {
  const ResourceDetails({
    super.key,
    required this.entry,
    required this.engine,
    required this.t,
    required this.size,
    required this.languageName,
    required this.openEntry,
    required this.linkedEntryFocus,
    this.management,
    this.onUpdate,
    this.updateFocus,
  });

  final Json entry;
  final Engine engine;
  final Translate t;
  final String Function(int) size;
  final String Function(String) languageName;
  final ValueChanged<String> openEntry;
  final FocusNode? Function(String) linkedEntryFocus;
  final Widget? management;
  final VoidCallback? onUpdate;
  final FocusNode? updateFocus;

  @override
  State<ResourceDetails> createState() => _ResourceDetailsState();
}

class _ResourceDetailsState extends State<ResourceDetails> {
  web.HTMLAudioElement? audio;
  String? previewError;
  int playback = 0;

  @override
  void dispose() {
    audio?.pause();
    super.dispose();
  }

  Future<void> preview(String operation, Json payload) async {
    final current = ++playback;
    audio?.pause();
    setState(() => previewError = null);
    try {
      final clip = await widget.engine.call(operation, payload);
      if (!mounted || current != playback) return;
      audio = web.HTMLAudioElement()..src = clip as String;
      await audio!.play().toDart;
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted && current == playback) {
        setState(() => previewError = widget.t('draft.sound_error'));
      }
    }
  }

  Widget row(String label, String value) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 9),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(child: Text(label)),
        const SizedBox(width: 12),
        Expanded(child: Text(value, textAlign: TextAlign.end)),
      ],
    ),
  );

  Widget voiceRow(String tag, {String? count, VoidCallback? play}) {
    final name = widget.languageName(tag);
    return ListTile(
      contentPadding: EdgeInsets.zero,
      title: Text(name),
      subtitle: count == null ? null : Text(count),
      trailing: play == null
          ? null
          : SpeakerButton(
              label: widget.t('a11y.preview_voice', {'language': name}),
              onPressed: play,
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final detail = object(widget.entry['details']);
    final kind = detail['kind'] as String;
    final shared = kind == 'translation';
    final dedicated = kind == 'dedicatedTranslation';
    final systemVoice = kind == 'systemSpeech';
    final bytes =
        (shared ? detail['sharedBytes'] : widget.entry['sizeBytes']) as int;
    final size = widget.size(bytes);
    final release = widget.entry['modelRelease'];
    final status = widget.management == null && release != null
        ? releaseLabels(object(release), t, includeOrigin: false)
        : '';
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ResourceSummary(
              label: t(switch (kind) {
                'translation' => 'resources.sentence_translation',
                'systemSpeech' => 'storage.used_by_app',
                'languageModel' => 'resources.local_language_model',
                'dedicatedTranslation' => 'resources.translation_model',
                _ => 'resources.voice_pack',
              }),
              amount: shared
                  ? t('resources.shared_disk_bytes', {'size': size})
                  : systemVoice
                  ? size
                  : t('resources.size.occupied', {'size': size}),
              installed:
                  shared ||
                      systemVoice ||
                      (dedicated && widget.entry['modelRelease'] == null)
                  ? null
                  : t('resources.installed'),
            ),
            const SizedBox(height: 12),
            Card(
              margin: EdgeInsets.zero,
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (kind == 'languageModel') ...[
                      row(
                        t('resources.purpose'),
                        t('resources.local_model_purpose'),
                      ),
                      row(
                        t('resources.model_runtime'),
                        detail['runtime'] as String,
                      ),
                      if (detail['source'] != null)
                        row(
                          t('resources.model_source'),
                          t('resources.model_source_${detail['source']}'),
                        ),
                      for (final file in objects(
                        widget.entry['children'] ?? const [],
                      ))
                        row(
                          t(file['labelKey'] as String),
                          widget.size(file['sizeBytes'] as int),
                        ),
                      if (detail['runnerConfigured'] == false)
                        Padding(
                          padding: const EdgeInsets.only(top: 8),
                          child: Text(t('resources.hub.runner_missing')),
                        ),
                    ],
                    if (shared || dedicated) ...[
                      Text(
                        t('resources.translation_directions'),
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                      if (dedicated)
                        row(
                          t('resources.model_runtime'),
                          detail['runtime'] as String,
                        ),
                      for (final direction in object(
                        detail['directions'],
                      ).entries) ...[
                        if (detail['direction'] != null)
                          row(
                            t('resources.translation_source_language'),
                            widget.languageName(direction.key),
                          ),
                        row(
                          detail['direction'] != null
                              ? t('resources.translation_target_language')
                              : widget.languageName(direction.key),
                          (direction.value as List)
                              .cast<String>()
                              .map(widget.languageName)
                              .join(' · '),
                        ),
                      ],
                      if (detail['runnerConfigured'] == false)
                        Text(t('resources.translation_runner_required')),
                      if (shared)
                        Align(
                          alignment: Alignment.centerLeft,
                          child: OutlinedButton(
                            focusNode: widget.linkedEntryFocus(
                              detail['modelEntry'] as String,
                            ),
                            onPressed: () => widget.openEntry(
                              detail['modelEntry'] as String,
                            ),
                            child: Text(t('resources.shared_model')),
                          ),
                        ),
                    ],
                    if (kind == 'recordings') ...[
                      row(
                        t('resources.voice_type'),
                        t('resources.recorded_voice'),
                      ),
                      row(
                        t('resources.language_pack'),
                        t('resources.release_name', {
                          'name': detail['packId'] as String,
                          'revision': detail['revision'] as int,
                        }),
                      ),
                      for (final recording in objects(detail['languages']))
                        voiceRow(
                          recording['tag'] as String,
                          count: t('resources.clip_count', {
                            'count': recording['clipCount'] as int,
                          }),
                          play: recording['canPreview'] == true
                              ? () => preview('previewResourceRecording', {
                                  'releaseId': detail['releaseEntry'],
                                  'fingerprint': detail['fingerprint'],
                                  'language': recording['tag'],
                                })
                              : null,
                        ),
                      Align(
                        alignment: Alignment.centerLeft,
                        child: OutlinedButton(
                          focusNode: widget.linkedEntryFocus(
                            detail['releaseEntry'] as String,
                          ),
                          onPressed: () => widget.openEntry(
                            detail['releaseEntry'] as String,
                          ),
                          child: Text(t('resources.manage_owner_pack')),
                        ),
                      ),
                    ],
                    if (kind == 'neuralSpeech') ...[
                      row(
                        t('resources.voice_type'),
                        t('resources.neural_voice'),
                      ),
                      row(
                        t('resources.voice_engine'),
                        detail['provider'] as String,
                      ),
                      voiceRow(
                        detail['language'] as String,
                        play: detail['runnerConfigured'] == true
                            ? () => preview('previewNeuralVoice', {
                                'releaseId': widget.entry['id'],
                                'fingerprint':
                                    widget.entry['modelRelease']['fingerprint'],
                                'language': detail['language'],
                              })
                            : null,
                      ),
                      if (detail['runnerConfigured'] == false)
                        Text(t('resources.speech_runner_required')),
                    ],
                    if (systemVoice) ...[
                      row(
                        t('resources.voice_engine'),
                        detail['provider'] as String,
                      ),
                      for (final language
                          in (detail['languages'] as List).cast<String>()) ...[
                        const Divider(height: 1),
                        voiceRow(
                          language,
                          play: () => preview('previewSystemVoice', {
                            'language': language,
                          }),
                        ),
                      ],
                    ],
                    if (status.isNotEmpty) Text(status),
                    if (previewError != null)
                      Semantics(
                        liveRegion: true,
                        child: Text(
                          previewError!,
                          style: TextStyle(
                            color: Theme.of(context).colorScheme.error,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
            if (widget.management case final Widget actions) ...[
              const SizedBox(height: 12),
              actions,
            ] else if (widget.onUpdate != null) ...[
              const SizedBox(height: 12),
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: OutlinedButton(
                  focusNode: widget.updateFocus,
                  onPressed: widget.onUpdate,
                  child: Text(t('resource_import.update')),
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}
