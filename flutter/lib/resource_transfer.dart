import 'dart:async';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;
import 'resource_recovery.dart';
import 'storage.dart' show byteRange, formatBytes;

class ResourceTransferScreen extends StatefulWidget {
  const ResourceTransferScreen({
    super.key,
    required this.engine,
    required this.t,
    required this.onClose,
    required this.refreshStorage,
    required this.activate,
    required this.keyboardEntry,
    this.expectedPackId,
    this.expectedKind,
    this.expectedVariant,
    this.recovered,
    this.storageSnapshot,
  });

  final Engine engine;
  final Translate t;
  final ValueChanged<Json?> onClose;
  final Future<void> Function() refreshStorage;
  final Future<void> Function(PendingResourceImport?) activate;
  final bool keyboardEntry;
  final String? expectedPackId;
  final String? expectedKind;
  final String? expectedVariant;
  final RecoveredResourceImport? recovered;
  final Json? storageSnapshot;

  @override
  State<ResourceTransferScreen> createState() => _ResourceTransferScreenState();
}

class _ResourceTransferScreenState extends State<ResourceTransferScreen> {
  Json? preview;
  Json? installed;
  Json? progress;
  PendingResourceImport? pending;
  bool busy = true;
  bool canceling = false;
  bool failed = false;
  bool deleteOriginal = false;
  final backFocus = FocusNode();
  bool get canCancelBuild =>
      busy &&
      installed == null &&
      preview != null &&
      !canceling &&
      progress?['canCancel'] != false;

  @override
  void initState() {
    super.initState();
    if (widget.recovered case final RecoveredResourceImport recovered) {
      pending = recovered.pending;
      installed = recovered.installed;
      deleteOriginal = recovered.pending.deleteOriginal;
      busy = false;
      return;
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) unawaited(choose(keyboard: widget.keyboardEntry));
    });
  }

  @override
  void dispose() {
    backFocus.dispose();
    final selected = preview;
    if (selected != null &&
        installed == null &&
        pending == null &&
        !canceling &&
        !busy) {
      unawaited(
        widget.engine
            .call('cancelResourceImport', {'token': selected['token']})
            .then<void>((_) {})
            .catchError((Object failure) => debugPrint(failure.toString())),
      );
    }
    super.dispose();
  }

  Future<void> choose({required bool keyboard}) async {
    setState(() {
      busy = true;
      failed = false;
    });
    try {
      final picked = await widget.engine.command('choose_resource_file', {
        'expectedPackId': ?widget.expectedPackId,
        'expectedKind': ?widget.expectedKind,
        if (widget.expectedKind == 'translationModel')
          'expectedDirection': ?widget.expectedVariant,
        if (widget.expectedKind == 'speechModel')
          'expectedLanguage': ?widget.expectedVariant,
        'labels': {
          'title': widget.t('resource_import.choose_file'),
          'open': widget.t('common.select'),
          'cancel': widget.t('common.cancel'),
        },
      });
      if (picked == null) {
        if (mounted) widget.onClose(null);
        return;
      }
      final selected = object(picked);
      if (!mounted) {
        await widget.engine.call('cancelResourceImport', {
          'token': selected['token'],
        });
        return;
      }
      setState(() => preview = selected);
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) setState(() => failed = true);
    } finally {
      if (mounted) {
        setState(() => busy = false);
        if (keyboard) focusBack();
      }
    }
  }

  void focusBack() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted &&
          backFocus.context?.mounted == true &&
          backFocus.canRequestFocus) {
        backFocus.requestFocus();
      }
    });
  }

  Future<void> install() async {
    final selected = preview;
    if (busy || canceling || selected == null) return;
    final keyboard =
        FocusManager.instance.highlightMode == FocusHighlightMode.traditional;
    final engine = widget.engine;
    final handoff = PendingResourceImport(
      token: selected['token'] as String,
      filename: selected['filename'] as String,
      sourceBytes: selected['sourceBytes'] as int,
      deleteOriginal: deleteOriginal,
    );
    setState(() {
      pending = handoff;
      progress = null;
      busy = true;
      failed = false;
    });
    if (keyboard) focusBack();
    rememberResourceImport(handoff);
    try {
      Json? result;
      try {
        final commit = engine.call('commitResourceImport', {
          'token': handoff.token,
          'deleteOriginal': handoff.deleteOriginal,
        });
        unawaited(watchProgress(handoff));
        result = object(await commit);
      } catch (failure) {
        if (mounted && !canceling) debugPrint(failure.toString());
        result = await recoverResourceImport(
          engine,
          handoff,
          () => mounted,
          retryBusy: true,
        );
      }
      if (!mounted) return;
      setState(() {
        installed = result;
        failed = result == null;
      });
      if (result != null) await widget.refreshStorage();
    } catch (failure) {
      debugPrint(failure.toString());
    } finally {
      if (mounted) {
        setState(() => busy = false);
        if (keyboard &&
            (backFocus.hasFocus ||
                FocusManager.instance.primaryFocus is FocusScopeNode)) {
          focusBack();
        }
      }
    }
  }

  Future<void> watchProgress(PendingResourceImport handoff) async {
    bool watching() =>
        mounted && identical(pending, handoff) && busy && installed == null;
    const pollInterval = Duration(milliseconds: 250);
    var delay = pollInterval;
    while (watching()) {
      try {
        final update = await widget.engine.call('getResourceImportProgress', {
          'token': handoff.token,
        });
        if (!watching()) return;
        delay = pollInterval;
        if (update != null) setState(() => progress = object(update));
      } catch (failure) {
        if (!watching()) return;
        if (delay == pollInterval) debugPrint('$failure');
        delay = const Duration(seconds: 1);
      }
      await Future<void>.delayed(delay);
    }
  }

  Future<void> cancelBuild() async {
    if (canceling || !canCancelBuild) return;
    final token = preview!['token'] as String;
    setState(() => canceling = true);
    try {
      final accepted = await widget.engine.call('cancelResourceImport', {
        'token': token,
      });
      if (accepted == true) {
        clearResourceImport(token);
        if (mounted) {
          preview = null;
          widget.onClose(null);
        }
      }
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) setState(() => failed = true);
    } finally {
      if (mounted) setState(() => canceling = false);
    }
  }

  Future<void> close() async {
    final selected = preview;
    if (busy || canceling) return;
    setState(() => canceling = true);
    try {
      if (installed != null) {
        if (pending case final PendingResourceImport handoff) {
          clearResourceImport(handoff.token);
        }
      } else if (selected != null) {
        final token = selected['token'] as String;
        final accepted = await widget.engine.call('cancelResourceImport', {
          'token': token,
        });
        if (accepted == true) clearResourceImport(token);
        preview = null;
      }
    } catch (failure) {
      debugPrint(failure.toString());
    }
    if (mounted) widget.onClose(installed);
  }

  Future<void> restart() async {
    setState(() {
      busy = true;
      failed = false;
    });
    try {
      await widget.activate(pending);
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) setState(() => failed = true);
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Widget detail(String key, String value, {bool announce = false}) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 6),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(child: Text(widget.t(key))),
        const SizedBox(width: 12),
        Expanded(
          child: Semantics(
            liveRegion: announce,
            child: Text(value, textAlign: TextAlign.end),
          ),
        ),
      ],
    ),
  );

  String installedSize(Json? selected, Json? result) {
    if (result != null) return formatBytes(result['installedBytes'] as int);
    final min = selected!['estimatedInstalledMinBytes'] as int?;
    final max = selected['estimatedInstalledBytes'] as int;
    return min == null
        ? formatBytes(max)
        : widget.t('resource_import.estimated_size_range', byteRange(min, max));
  }

  Widget buildProgress(BuildContext context, Json selected) {
    final t = widget.t;
    final status = t(
      canceling
          ? 'resource_import.canceling'
          : switch (progress?['stage']) {
              'verifying' => 'resource_import.verifying_installation',
              'publishing' => 'resource_import.publishing',
              'removingOriginal' =>
                selected['originalRemoval'] == 'delete'
                    ? 'resource_import.deleting_original'
                    : 'resource_import.removing_original',
              _ =>
                selected['buildsDatabase'] == true
                    ? 'resource_import.building_database'
                    : 'resource_import.importing_content',
            },
    );
    final total = progress?['totalBytes'] as int? ?? 0;
    final read = progress?['bytesRead'] as int? ?? 0;
    final int? percent =
        progress?['stage'] == 'staging' && total > 0 && !canceling
        ? (100 * read) ~/ total
        : null;
    final percentText = percent == null
        ? null
        : '${MaterialLocalizations.of(context).formatDecimal(percent)}%';
    final name =
        selected['title'] as String? ??
        '${selected['packId']} ${selected['revision']}';
    final cancel = canCancelBuild ? cancelBuild : null;
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                IconButton(
                  onPressed: cancel,
                  focusNode: backFocus,
                  tooltip: t('common.back'),
                  icon: const Icon(Icons.arrow_back),
                ),
                Expanded(
                  child: Text(
                    t('resource_import.in_progress'),
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            Card(
              margin: EdgeInsets.zero,
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Text(name, style: Theme.of(context).textTheme.titleMedium),
                    const SizedBox(height: 14),
                    Row(
                      children: [
                        Expanded(
                          child: Semantics(
                            liveRegion: true,
                            child: Text(status),
                          ),
                        ),
                        if (percentText != null)
                          ExcludeSemantics(child: Text(percentText)),
                      ],
                    ),
                    const SizedBox(height: 8),
                    LinearProgressIndicator(
                      value: percent == null ? null : percent / 100,
                      semanticsLabel: status,
                      semanticsValue: percentText,
                    ),
                    const SizedBox(height: 16),
                    Text(selected['filename'] as String),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 16),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton(
                onPressed: cancel,
                child: Text(t('resource_import.cancel')),
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final palette = StudyPalette.of(context);
    final selected = preview;
    final result = installed;
    if (selected != null && result == null && busy) {
      return buildProgress(context, selected);
    }
    final identity = result ?? selected;
    final restartRequired =
        result?['restartRequired'] == true &&
        (widget.recovered == null ||
            !resourceImportRunning(result!, widget.storageSnapshot));
    final filename = selected?['filename'] as String? ?? pending?.filename;
    final sourceBytes =
        selected?['sourceBytes'] as int? ?? pending?.sourceBytes;
    final kind = identity?['kind'] ?? widget.expectedKind;
    final model = kind != null && kind != 'languagePack';
    final direction = RegExp(r'^(zh-CN|en|ja|ko)-(zh-CN|en|ja|ko)$')
        .firstMatch(identity?['direction'] as String? ?? '');
    String languageName(String tag) =>
        t('language.name.${tag == 'zh-CN' ? 'zh' : tag}');
    final peak = selected?['estimatedPeakAdditionalBytes'] as int?;
    final locked = busy || canceling;
    const actionStyle = ButtonStyle(
      minimumSize: WidgetStatePropertyAll(Size(0, 44)),
      visualDensity: VisualDensity.standard,
    );
    final closeLabel = t(result != null ? 'common.done' : 'common.cancel');
    final status = canceling
        ? 'resource_import.canceling'
        : selected != null
        ? 'resource_import.in_progress'
        : kind == 'translationModel'
        ? 'resource_import.translation_verifying'
        : kind == 'speechModel'
        ? 'resource_import.speech_verifying'
        : model
        ? 'resource_import.model_verifying'
        : 'resource_import.verifying';
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                if (!busy && !canceling)
                  IconButton(
                    onPressed: close,
                    focusNode: backFocus,
                    tooltip: t('common.back'),
                    icon: const Icon(Icons.arrow_back),
                  ),
                Expanded(
                  child: Text(
                    t(
                      result == null
                          ? 'resource_import.title'
                          : 'resource_import.complete',
                    ),
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            Card(
              margin: EdgeInsets.zero,
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (identity != null &&
                        filename != null &&
                        sourceBytes != null) ...[
                      Row(
                        children: [
                          if (result != null) ...[
                            Icon(
                              Icons.check_circle,
                              size: 20,
                              color: palette.success,
                            ),
                            const SizedBox(width: 8),
                          ],
                          Expanded(
                            child: Text(
                              model
                                  ? identity['title'] as String
                                  : '${identity['packId']} ${identity['revision']}',
                              style: Theme.of(context).textTheme.titleMedium,
                            ),
                          ),
                        ],
                      ),
                      if (result == null) ...[
                        const SizedBox(height: 4),
                        Text(filename, style: TextStyle(color: palette.quiet)),
                      ],
                      const Divider(),
                      if (direction != null)
                        detail(
                          'resources.translation_directions',
                          '${languageName(direction.group(1)!)} → ${languageName(direction.group(2)!)}',
                        ),
                      if (identity['language'] case final String language)
                        detail(
                          'language.learning_language',
                          languageName(language),
                        ),
                      if (result == null)
                        detail(switch (kind) {
                          'translationModel' =>
                            'resource_import.translation_source_size',
                          'languageModel' =>
                            'resource_import.model_source_size',
                          _ => 'resource_import.source_size',
                        }, formatBytes(sourceBytes)),
                      detail(
                        result == null
                            ? 'resource_import.estimated_installed'
                            : 'resource_import.actual_installed_size',
                        installedSize(selected, result),
                      ),
                      if (result == null && peak != null)
                        detail(
                          'resource_import.estimated_peak_space',
                          formatBytes(peak),
                        ),
                      if (result != null) ...[
                        const Divider(),
                        detail(
                          'resource_import.original_file',
                          t(switch (result['sourceOutcome']) {
                            'trashed' => 'resource_import.original_trashed',
                            'deleted' => 'resource_import.original_deleted',
                            'unconfirmed' =>
                              'resource_import.original_removal_unconfirmed',
                            _ => 'resource_import.original_retained',
                          }),
                          announce: true,
                        ),
                        if (result['sourceOutcome'] == 'retained')
                          Semantics(
                            liveRegion: true,
                            child: Text(
                              t('resource_import.original_removal_failed'),
                            ),
                          ),
                      ],
                      if (identity['runnerConfigured'] == false)
                        Text(
                          t(
                            kind == 'speechModel'
                                ? 'resources.speech_runner_required'
                                : 'resources.translation_runner_required',
                          ),
                        ),
                      if (kind == 'languageModel' &&
                          result == null &&
                          selected?['includesExecutable'] != false)
                        Text(t('resource_import.model_executable')),
                    ],
                    if (busy || canceling)
                      Semantics(liveRegion: true, child: Text(t(status))),
                    if (failed && !canceling)
                      Semantics(
                        liveRegion: true,
                        child: Text(
                          t(switch (kind) {
                            'translationModel' =>
                              'resource_import.translation_failed',
                            'languageModel' => 'resource_import.model_failed',
                            'speechModel' => 'resource_import.speech_failed',
                            _ => 'resource_import.failed',
                          }),
                        ),
                      ),
                  ],
                ),
              ),
            ),
            if (result == null && selected != null) ...[
              const SizedBox(height: 16),
              Card(
                margin: EdgeInsets.zero,
                child: SwitchListTile.adaptive(
                  title: Text(
                    t(
                      selected['originalRemoval'] == 'delete'
                          ? 'resource_import.delete_original_permanently'
                          : 'resource_import.delete_original',
                    ),
                  ),
                  value: deleteOriginal,
                  onChanged: locked || selected['canDeleteOriginal'] != true
                      ? null
                      : (value) => setState(() => deleteOriginal = value),
                ),
              ),
            ],
            const SizedBox(height: 16),
            if (result != null && !restartRequired)
              FilledButton(
                style: actionStyle,
                onPressed: locked ? null : close,
                child: Text(closeLabel),
              )
            else
              Row(
                children: [
                  Expanded(
                    child: OutlinedButton(
                      style: actionStyle,
                      onPressed: locked ? null : close,
                      child: Text(closeLabel),
                    ),
                  ),
                  if (failed &&
                      !locked &&
                      selected == null &&
                      result == null) ...[
                    const SizedBox(width: 12),
                    Expanded(
                      child: FilledButton(
                        style: actionStyle,
                        onPressed: () => choose(
                          keyboard:
                              FocusManager.instance.highlightMode ==
                              FocusHighlightMode.traditional,
                        ),
                        child: Text(t('resource_import.choose_file')),
                      ),
                    ),
                  ] else if (restartRequired || selected != null) ...[
                    const SizedBox(width: 12),
                    Expanded(
                      child: FilledButton(
                        style: actionStyle,
                        onPressed: locked
                            ? null
                            : restartRequired
                            ? restart
                            : install,
                        child: Text(
                          t(
                            !restartRequired
                                ? 'common.import'
                                : switch (kind) {
                                    'speechModel' =>
                                      'resource_import.speech_restart',
                                    'languageModel' || 'translationModel' =>
                                      'resource_import.model_restart',
                                    _ => 'resource_import.restart',
                                  },
                          ),
                          textAlign: TextAlign.center,
                        ),
                      ),
                    ),
                  ],
                ],
              ),
          ],
        ),
      ),
    );
  }
}
