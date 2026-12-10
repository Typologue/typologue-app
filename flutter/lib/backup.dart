import 'dart:async';
import 'dart:convert';
import 'dart:js_interop';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'bridge.dart';
import 'appearance.dart';

class BackupPanel extends StatefulWidget {
  const BackupPanel({
    required this.engine,
    required this.t,
    required this.preferences,
    required this.nativeSave,
    required this.nativeOpen,
    required this.accent,
    required this.border,
    required this.backFocus,
    required this.onBack,
    required this.onRestored,
    super.key,
  });

  final Engine engine;
  final String Function(String) t;
  final Json Function() preferences;
  final bool nativeSave;
  final bool nativeOpen;
  final Color accent;
  final Color border;
  final FocusNode backFocus;
  final VoidCallback onBack;
  final Future<void> Function(Json) onRestored;

  @override
  State<BackupPanel> createState() => _BackupPanelState();
}

class _BackupPanelState extends State<BackupPanel> {
  static const sizeLimit = 64 * 1024 * 1024;
  final restoreFocus = FocusNode();
  final backupExportFocus = FocusNode();
  final mistakeExportFocus = FocusNode();
  bool busy = false;
  bool failed = false;
  String message = '';

  @override
  void dispose() {
    restoreFocus.dispose();
    backupExportFocus.dispose();
    mistakeExportFocus.dispose();
    super.dispose();
  }

  void status(String next, {bool pending = false, bool failure = false}) {
    if (!mounted) return;
    setState(() {
      busy = pending;
      message = next;
      failed = failure;
    });
  }

  void chooseBackup() {
    if (widget.nativeOpen) {
      unawaited(
        prepareRestore(
          (engine) => engine.command('choose_study_backup', {
            'labels': {
              'title': widget.t('settings.backup.restore'),
              'open': widget.t('files.choose'),
              'cancel': widget.t('common.cancel'),
            },
          }),
        ),
      );
      return;
    }
    unawaited(prepareRestore(chooseBrowserBackup));
  }

  Future<dynamic> chooseBrowserBackup(Engine engine) async {
    final selected = Completer<web.File?>();
    final picker = web.HTMLInputElement()
      ..type = 'file'
      ..accept = '.zip,application/zip';
    picker.addEventListener(
      'change',
      ((web.Event _) {
        if (!selected.isCompleted) selected.complete(picker.files?.item(0));
      }).toJS,
    );
    picker.addEventListener(
      'cancel',
      ((web.Event _) {
        if (!selected.isCompleted) selected.complete(null);
      }).toJS,
    );
    picker.click();

    final file = await selected.future;
    if (file == null || !mounted) return null;
    if (file.size > sizeLimit || !file.name.toLowerCase().endsWith('.zip')) {
      throw const FormatException('Invalid backup file');
    }
    final bytes = (await file.arrayBuffer().toDart).toDart.asUint8List();
    if (!mounted) return null;
    return engine.call('stageBackup', {
      'filename': file.name,
      'base64': base64Encode(bytes),
    });
  }

  Future<void> prepareRestore(Future<dynamic> Function(Engine) load) async {
    if (busy) return;
    final previous = (message: message, failed: failed);
    status('settings.backup.validating', pending: true);
    final engine = widget.engine;
    late Json preview;
    try {
      final result = await load(engine);
      if (result == null) {
        finishRestore(previous.message, failure: previous.failed);
        return;
      }
      preview = object(result);
    } catch (failure) {
      debugPrint(failure.toString());
      finishRestore('settings.backup.invalid', failure: true);
      return;
    }
    final token = preview['token'] as String;
    if (!mounted) {
      await cancelStage(engine, token);
      return;
    }
    status('', pending: true);
    final restored = await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      builder: (context) => _RestoreDialog(
        preview: preview,
        t: widget.t,
        restore: () async {
          final result = object(
            await engine.call('restoreBackup', {'token': token}),
          );
          if (!mounted) return;
          try {
            await widget.onRestored(result);
          } catch (failure) {
            debugPrint(failure.toString());
          }
        },
      ),
    );
    if (restored != true) {
      await cancelStage(engine, token);
      finishRestore('');
      return;
    }
    finishRestore('settings.backup.restored');
  }

  void finishRestore(String message, {bool failure = false}) {
    if (!mounted) return;
    status(message, failure: failure);
    focusAction(restoreFocus);
  }

  void focusAction(FocusNode node) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && node.context?.mounted == true) node.requestFocus();
    });
  }

  Future<void> cancelStage(Engine engine, String token) async {
    try {
      await engine.call('cancelBackup', {'token': token});
    } catch (failure) {
      debugPrint(failure.toString());
    }
  }

  Future<void> save(String kind) async {
    if (busy) return;
    final t = widget.t;
    final request = <String, dynamic>{
      'kind': kind,
      if (kind == 'backup') 'preferences': widget.preferences(),
    };
    status('settings.backup.saving', pending: true);
    try {
      if (widget.nativeSave) {
        final saved = await widget.engine.command('save_study_export', {
          'request': request,
          'labels': {
            'title': t('files.save'),
            'save': t('common.save'),
            'cancel': t('common.cancel'),
          },
        });
        status(saved == true ? 'settings.backup.saved' : '');
      } else {
        final file = object(await widget.engine.call('exportStudy', request));
        if (!mounted) return;
        final mime = file['extension'] == 'zip'
            ? 'application/zip'
            : 'text/csv';
        final bytes = base64Decode(file['base64'] as String);
        final blob = web.Blob(
          [bytes.toJS].toJS,
          web.BlobPropertyBag(type: mime),
        );
        final url = web.URL.createObjectURL(blob);
        final link = web.HTMLAnchorElement()
          ..href = url
          ..download = file['filename'] as String;
        web.document.body!.append(link);
        link.click();
        link.remove();
        Timer(const Duration(seconds: 5), () => web.URL.revokeObjectURL(url));
        status('settings.backup.download_ready');
      }
    } catch (failure) {
      debugPrint(failure.toString());
      status('settings.backup.export_failed', failure: true);
    } finally {
      if (mounted)
        focusAction(kind == 'backup' ? backupExportFocus : mistakeExportFocus);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final rows = [
      (
        'settings.backup.export',
        'ZIP',
        () => save('backup'),
        backupExportFocus,
      ),
      ('settings.backup.restore', 'ZIP', chooseBackup, restoreFocus),
      (
        'settings.backup.export_mistakes',
        'CSV',
        () => save('mistakes'),
        mistakeExportFocus,
      ),
    ];
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 690),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                IconButton(
                  tooltip: t('common.back'),
                  focusNode: widget.backFocus,
                  onPressed: widget.onBack,
                  color: widget.accent,
                  icon: const Icon(Icons.arrow_back),
                ),
                Expanded(
                  child: Text(
                    t('settings.backup_restore'),
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            DecoratedBox(
              decoration: BoxDecoration(
                color: StudyPalette.of(context).panel,
                border: Border.all(color: widget.border),
                borderRadius: BorderRadius.circular(14),
              ),
              child: Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 4,
                ),
                child: Column(
                  children: [
                    for (final (index, item) in rows.indexed) ...[
                      if (index > 0) Divider(height: 1, color: widget.border),
                      ListTile(
                        focusNode: item.$4,
                        contentPadding: EdgeInsets.zero,
                        enabled: !busy,
                        title: Text(t(item.$1)),
                        trailing: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Text(item.$2),
                            const SizedBox(width: 5),
                            const Icon(Icons.chevron_right, size: 18),
                          ],
                        ),
                        onTap: busy ? null : item.$3,
                      ),
                    ],
                  ],
                ),
              ),
            ),
            if (message.isNotEmpty)
              Padding(
                padding: const EdgeInsets.only(top: 14),
                child: Semantics(
                  liveRegion: true,
                  child: Text(
                    t(message),
                    style: TextStyle(
                      color: failed
                          ? Theme.of(context).colorScheme.error
                          : null,
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _RestoreDialog extends StatefulWidget {
  const _RestoreDialog({
    required this.preview,
    required this.t,
    required this.restore,
  });

  final Json preview;
  final String Function(String) t;
  final Future<void> Function() restore;

  @override
  State<_RestoreDialog> createState() => _RestoreDialogState();
}

class _RestoreDialogState extends State<_RestoreDialog> {
  final cancelFocus = FocusNode();
  bool busy = false;
  bool failed = false;

  @override
  void dispose() {
    cancelFocus.dispose();
    super.dispose();
  }

  Future<void> restore() async {
    if (busy) return;
    setState(() {
      busy = true;
      failed = false;
    });
    try {
      await widget.restore();
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) {
        setState(() {
          busy = false;
          failed = true;
        });
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) cancelFocus.requestFocus();
        });
      }
      return;
    }
    if (mounted) Navigator.of(context).pop(true);
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final palette = StudyPalette.of(context);
    final fields = [
      ('settings.backup.validation', 'common.validation_passed'),
      ('settings.backup.local_data', 'settings.backup.replaces_local_data'),
    ];
    final status = busy
        ? 'settings.backup.restoring'
        : 'settings.backup.restore_failed';
    return PopScope(
      canPop: !busy,
      child: AlertDialog(
        alignment: MediaQuery.sizeOf(context).width < 768
            ? const Alignment(0, 0.55)
            : Alignment.center,
        scrollable: true,
        backgroundColor: palette.panel,
        insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 24),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
        title: Text(t('settings.backup.restore')),
        content: SizedBox(
          width: 400,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                widget.preview['filename'] as String,
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
              const SizedBox(height: 10),
              Divider(height: 1, color: palette.border),
              Table(
                border: TableBorder(
                  horizontalInside: BorderSide(color: palette.border),
                ),
                columnWidths: const {
                  0: FlexColumnWidth(1),
                  1: FlexColumnWidth(1.5),
                },
                children: [
                  for (final (label, value) in fields)
                    TableRow(
                      children: [
                        Padding(
                          padding: const EdgeInsetsDirectional.fromSTEB(
                            0,
                            10,
                            8,
                            10,
                          ),
                          child: Text(
                            t(label),
                            style: TextStyle(color: palette.quiet),
                          ),
                        ),
                        Padding(
                          padding: const EdgeInsets.symmetric(vertical: 10),
                          child: Text(t(value), textAlign: TextAlign.end),
                        ),
                      ],
                    ),
                ],
              ),
              if (busy || failed)
                Semantics(
                  liveRegion: true,
                  child: Text(
                    t(status),
                    style: TextStyle(color: failed ? palette.error : null),
                  ),
                ),
            ],
          ),
        ),
        actions: [
          Row(
            children: [
              Expanded(
                child: OutlinedButton(
                  focusNode: cancelFocus,
                  autofocus: true,
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                  ),
                  onPressed: busy ? null : () => Navigator.of(context).pop(),
                  child: Text(t('common.cancel'), textAlign: TextAlign.center),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: FilledButton(
                  style: FilledButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                    backgroundColor: palette.errorSubtle,
                    foregroundColor: palette.error,
                  ),
                  onPressed: busy ? null : restore,
                  child: Text(
                    t('settings.backup.restore'),
                    textAlign: TextAlign.center,
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
