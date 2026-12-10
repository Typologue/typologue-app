// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'bridge.dart';
import 'appearance.dart';
import 'daily_study.dart' show Translate;

String releaseName(Json release, Translate t) =>
    release['title'] as String? ??
    t('resources.release_name', {
      'name': release['packId'] as String,
      'revision': release['revision'] as int,
    });

List<String> _releaseLabels(Json release, Translate t, bool includeOrigin) => [
  if (includeOrigin)
    t(
      release['title'] != null
          ? 'resources.model_source_managed'
          : 'resources.release_${release['origin']}',
    ),
  if (release['running'] == true) t('resources.release_running'),
  if (release['selected'] == true) t('resources.release_selected'),
];

String releaseLabels(Json release, Translate t, {bool includeOrigin = true}) =>
    _releaseLabels(release, t, includeOrigin).join(' \u00b7 ');

class ResourceSummary extends StatelessWidget {
  const ResourceSummary({
    super.key,
    required this.label,
    required this.amount,
    this.installed,
  });

  final String label;
  final String amount;
  final String? installed;

  @override
  Widget build(BuildContext context) {
    final color = StudyPalette.of(context).success;
    return Card(
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Wrap(
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 8,
              runSpacing: 4,
              children: [
                Text(label),
                if (installed case final String status)
                  Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.check_circle, size: 14, color: color),
                      const SizedBox(width: 4),
                      Text(status, style: TextStyle(color: color)),
                    ],
                  ),
              ],
            ),
            const SizedBox(height: 8),
            Text(amount, style: Theme.of(context).textTheme.titleLarge),
          ],
        ),
      ),
    );
  }
}

class ResourceReleaseDetails extends StatefulWidget {
  const ResourceReleaseDetails({
    super.key,
    required this.entry,
    required this.title,
    required this.engine,
    required this.t,
    required this.size,
    required this.languageName,
    required this.refresh,
    required this.activate,
    required this.onRemoved,
    this.onUpdate,
    this.updateFocus,
  });

  final Json entry;
  final String title;
  final Engine engine;
  final Translate t;
  final String Function(int) size;
  final String Function(String) languageName;
  final Future<void> Function() refresh;
  final Future<void> Function() activate;
  final Future<void> Function(bool) onRemoved;
  final VoidCallback? onUpdate;
  final FocusNode? updateFocus;

  @override
  State<ResourceReleaseDetails> createState() => _ResourceReleaseDetailsState();
}

class _ResourceReleaseDetailsState extends State<ResourceReleaseDetails> {
  final removalFocus = FocusNode();
  bool busy = false;
  String? error;

  @override
  void dispose() {
    removalFocus.dispose();
    super.dispose();
  }

  bool get model => widget.entry['modelRelease'] != null;

  Json get release =>
      object(widget.entry['modelRelease'] ?? widget.entry['release']);

  Json get request => {
    'releaseId': widget.entry['id'],
    'fingerprint': release['fingerprint'],
  };

  Future<void> change(String operation) async {
    setState(() {
      busy = true;
      error = null;
    });
    try {
      await widget.engine.call(operation, request);
      await widget.refresh();
    } catch (failure) {
      debugPrint('$failure');
      if (mounted) setState(() => error = 'resources.release_select_failed');
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> restart() async {
    setState(() {
      busy = true;
      error = null;
    });
    try {
      await widget.activate();
    } catch (failure) {
      debugPrint('$failure');
      if (mounted) setState(() => error = 'resources.release_select_failed');
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> confirmRemoval() async {
    final result = await showDialog<Json>(
      context: context,
      barrierColor: StudyPalette.of(context).scrim,
      barrierDismissible: false,
      builder: (_) => _ResourceRemovalDialog(
        t: widget.t,
        size: widget.size,
        release: release,
        name: widget.title,
        engine: widget.engine,
        request: request,
        operation: model ? 'removeInferenceRelease' : 'removeResourceRelease',
      ),
    );
    if (!mounted) return;
    if (result?['removed'] == true) {
      await widget.onRemoved(result!['storageReclaimed'] == true);
    } else {
      removalFocus.requestFocus();
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final item = release;
    final running = item['running'] == true;
    final selected = item['selected'] == true;
    final canSelect = item['canSelect'] == true;
    final restartRequired = model
        ? item['restartRequired'] == true
        : canSelect && selected && !running;
    final installed = item['origin'] == 'installed';
    final bundled = item['origin'] == 'bundled';
    final status = _releaseLabels(item, t, !model);
    final notice = installed && selected
        ? model
              ? 'resources.model_remove_selected'
              : 'resources.release_remove_selected'
        : installed && running
        ? 'resources.release_remove_running'
        : item['origin'] == 'override'
        ? 'resources.release_override_note'
        : null;
    final issue = error;
    final contents = (item['contents'] as List?)?.cast<String>() ?? const [];
    Widget fact(String label, Widget value) => Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Expanded(child: Text(t(label))),
          const SizedBox(width: 12),
          Expanded(child: value),
        ],
      ),
    );
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (!model) ...[
              ResourceSummary(
                label: t('resources.language_pack'),
                amount: t('resources.size.occupied', {
                  'size': widget.size(item['installedBytes'] as int),
                }),
                installed: t('resources.installed'),
              ),
              const SizedBox(height: 12),
            ],
            if (!model || status.isNotEmpty || notice != null || issue != null)
              Card(
                margin: EdgeInsets.zero,
                child: Padding(
                  padding: const EdgeInsets.all(16),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      if (status.isNotEmpty)
                        Wrap(
                          spacing: 8,
                          runSpacing: 4,
                          children: status.map(Text.new).toList(),
                        ),
                      if (!model) ...[
                        const Divider(height: 16),
                        fact(
                          'resources.applicable_language',
                          Text(
                            (item['languages'] as List)
                                .cast<String>()
                                .map(widget.languageName)
                                .join(', '),
                            textAlign: TextAlign.end,
                          ),
                        ),
                        if (contents.isNotEmpty) ...[
                          const Divider(height: 1),
                          fact(
                            'resources.contents',
                            Wrap(
                              alignment: WrapAlignment.end,
                              spacing: 6,
                              runSpacing: 4,
                              children: [
                                for (final (index, kind) in contents.indexed)
                                  Text(
                                    t('resources.contents.$kind') +
                                        (index + 1 == contents.length
                                            ? ''
                                            : ','),
                                  ),
                              ],
                            ),
                          ),
                        ],
                      ],
                      if (notice != null) ...[
                        const SizedBox(height: 8),
                        Text(t(notice)),
                      ],
                      if (issue != null) ...[
                        const SizedBox(height: 8),
                        Semantics(
                          liveRegion: true,
                          child: Text(
                            t(issue),
                            style: TextStyle(
                              color: Theme.of(context).colorScheme.error,
                            ),
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                if (widget.onUpdate != null)
                  OutlinedButton(
                    focusNode: widget.updateFocus,
                    onPressed: busy ? null : widget.onUpdate,
                    child: Text(t('resource_import.update')),
                  ),
                if (canSelect && (!selected || (!model && running)))
                  OutlinedButton(
                    onPressed: busy
                        ? null
                        : () => change(
                            model
                                ? 'selectInferenceRelease'
                                : 'selectResourceRelease',
                          ),
                    child: Text(
                      t(
                        bundled
                            ? 'resources.release_use_bundled'
                            : 'resources.release_use',
                      ),
                    ),
                  ),
                if (model && selected)
                  OutlinedButton(
                    onPressed: busy
                        ? null
                        : () => change('deactivateInferenceRelease'),
                    child: Text(t('resources.model_stop_using')),
                  ),
                if (restartRequired)
                  FilledButton(
                    onPressed: busy ? null : restart,
                    child: Text(
                      t(
                        model
                            ? 'resources.model_restart_app'
                            : 'resource_import.restart',
                      ),
                    ),
                  ),
                if (installed)
                  OutlinedButton(
                    focusNode: removalFocus,
                    onPressed: busy || item['canRemove'] != true
                        ? null
                        : confirmRemoval,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: Theme.of(context).colorScheme.error,
                    ),
                    child: Text(t('resources.uninstall')),
                  ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

class _ResourceRemovalDialog extends StatefulWidget {
  const _ResourceRemovalDialog({
    required this.t,
    required this.size,
    required this.release,
    required this.name,
    required this.engine,
    required this.request,
    required this.operation,
  });

  final Translate t;
  final String Function(int) size;
  final Json release;
  final String name;
  final Engine engine;
  final Json request;
  final String operation;

  @override
  State<_ResourceRemovalDialog> createState() => _ResourceRemovalDialogState();
}

class _ResourceRemovalDialogState extends State<_ResourceRemovalDialog> {
  bool busy = false;
  String? error;

  Future<void> remove() async {
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final result = object(
        await widget.engine.call(widget.operation, widget.request),
      );
      if (!mounted) return;
      if (result['removed'] == true) {
        Navigator.of(context).pop(result);
      } else {
        final reason = result['blocked'] as String?;
        setState(
          () => error = reason == null
              ? 'resources.release_remove_failed'
              : reason == 'selected' &&
                    widget.operation == 'removeInferenceRelease'
              ? 'resources.model_remove_selected'
              : 'resources.release_remove_$reason',
        );
      }
    } catch (failure) {
      debugPrint('$failure');
      if (mounted) setState(() => error = 'resources.release_remove_failed');
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final issue = error;
    final palette = StudyPalette.of(context);
    final tone = palette.error;
    Widget row(String label, String value) => Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(child: Text(t(label))),
        const SizedBox(width: 12),
        Expanded(child: Text(value, textAlign: TextAlign.end)),
      ],
    );
    return PopScope(
      canPop: !busy,
      child: AlertDialog(
        title: Text(t('resources.uninstall_title')),
        constraints: const BoxConstraints(maxWidth: 480),
        backgroundColor: palette.panel,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(13)),
        insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
        actionsPadding: const EdgeInsets.fromLTRB(24, 0, 24, 20),
        scrollable: true,
        content: SizedBox(
          width: 440,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                widget.name,
                style: const TextStyle(fontWeight: FontWeight.w700),
              ),
              const SizedBox(height: 9),
              const Divider(height: 16),
              row(
                'resources.installed_size',
                widget.size(widget.release['installedBytes'] as int),
              ),
              const Divider(height: 16),
              row('resources.study_records', t('common.retained')),
              if (issue != null) ...[
                const SizedBox(height: 8),
                Semantics(
                  liveRegion: true,
                  child: Text(t(issue), style: TextStyle(color: tone)),
                ),
              ],
            ],
          ),
        ),
        actions: [
          Row(
            children: [
              Expanded(
                child: OutlinedButton(
                  autofocus: true,
                  onPressed: busy ? null : () => Navigator.of(context).pop(),
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                  ),
                  child: Text(t('common.cancel')),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: FilledButton(
                  onPressed: busy ? null : remove,
                  style: FilledButton.styleFrom(
                    backgroundColor: palette.errorAction,
                    foregroundColor: StudyPalette.onAction,
                    minimumSize: const Size(0, 44),
                    visualDensity: VisualDensity.standard,
                  ),
                  child: Text(t('resources.uninstall')),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
