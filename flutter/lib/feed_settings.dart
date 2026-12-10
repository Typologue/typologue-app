import 'dart:async';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;
import 'language_picker.dart';

class FeedSettings extends StatefulWidget {
  const FeedSettings({
    super.key,
    required this.engine,
    required this.t,
    required this.languageName,
    required this.initialLanguage,
    required this.onBack,
  });

  final Engine engine;
  final Translate t;
  final String Function(String) languageName;
  final String initialLanguage;
  final VoidCallback onBack;

  @override
  State<FeedSettings> createState() => _FeedSettingsState();
}

class _FeedSettingsState extends State<FeedSettings> {
  final name = TextEditingController();
  final url = TextEditingController();
  final returnFocus = FocusNode();
  final listController = ScrollController(keepScrollOffset: false);
  double listScroll = 0;
  List<Json> feeds = [];
  String? id;
  String? error;
  late String language = widget.initialLanguage;
  bool enabled = true;
  bool editing = false;
  bool loading = true;

  @override
  void initState() {
    super.initState();
    unawaited(load());
  }

  @override
  void dispose() {
    name.dispose();
    url.dispose();
    returnFocus.dispose();
    listController.dispose();
    super.dispose();
  }

  Future<void> load() async {
    try {
      final result = objects(await widget.engine.call('listFeeds', {}));
      if (mounted) setState(() => feeds = result);
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) setState(() => error = 'draft.error');
    } finally {
      if (mounted) setState(() => loading = false);
    }
  }

  void edit(Json? item) {
    listScroll = listController.hasClients ? listController.offset : 0;
    setState(() {
      id = item?['id'] as String?;
      name.text = item?['name'] as String? ?? '';
      url.text = item?['url'] as String? ?? '';
      language = item?['lang'] as String? ?? widget.initialLanguage;
      enabled = item == null || item['enabled'] == true;
      editing = true;
      error = null;
    });
  }

  void restoreListPosition() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || editing) return;
      if (listController.hasClients) {
        listController.jumpTo(
          listScroll.clamp(0, listController.position.maxScrollExtent),
        );
      }
      returnFocus.requestFocus();
    });
  }

  void back() {
    if (loading && editing) return;
    if (!editing) return widget.onBack();
    setState(() {
      editing = false;
      error = null;
    });
    restoreListPosition();
  }

  Future<void> save() async {
    if (loading) return;
    setState(() {
      loading = true;
      error = null;
    });
    try {
      final item = object(
        await widget.engine.call('saveFeed', {
          if (id != null) 'id': id,
          'name': name.text.trim(),
          'url': url.text.trim(),
          'language': language,
          'enabled': enabled,
        }),
      );
      if (!mounted) return;
      setState(() {
        final index = feeds.indexWhere((feed) => feed['id'] == item['id']);
        if (index < 0) {
          feeds.add(item);
        } else {
          feeds[index] = item;
        }
        editing = false;
      });
      restoreListPosition();
    } catch (failure) {
      debugPrint(failure.toString());
      if (mounted) setState(() => error = 'settings.feeds.invalid');
    } finally {
      if (mounted) setState(() => loading = false);
    }
  }

  Widget field(
    String label,
    String identifier,
    TextEditingController controller,
    int limit, {
    TextInputType? keyboardType,
  }) {
    final palette = StudyPalette.of(context);
    final border = OutlineInputBorder(
      borderRadius: BorderRadius.circular(9),
      borderSide: BorderSide(color: palette.border),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ExcludeSemantics(child: Text(label)),
        const SizedBox(height: 6),
        Semantics(
          label: label,
          identifier: identifier,
          container: true,
          textField: true,
          child: TextField(
            controller: controller,
            enabled: !loading,
            keyboardType: keyboardType,
            inputFormatters: [LengthLimitingTextInputFormatter(limit)],
            decoration: InputDecoration(
              filled: true,
              fillColor: palette.panel,
              border: border,
              enabledBorder: border,
            ),
          ),
        ),
      ],
    );
  }

  Widget editor(Translate t, StudyPalette palette) {
    final shape = RoundedRectangleBorder(
      borderRadius: BorderRadius.circular(9),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        field(t('settings.feeds.name'), 'feed-name', name, 100),
        const SizedBox(height: 16),
        field(
          t('settings.feeds.url'),
          'feed-url',
          url,
          2048,
          keyboardType: TextInputType.url,
        ),
        const SizedBox(height: 16),
        LanguagePickerField(
          t: t,
          languageName: widget.languageName,
          value: language,
          choices: const ['ja', 'en', 'ko'],
          expanded: true,
          onChanged: loading ? null : (item) => setState(() => language = item),
        ),
        const SizedBox(height: 16),
        Card(
          margin: EdgeInsets.zero,
          elevation: 0,
          color: palette.panel,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: BorderSide(color: palette.border),
          ),
          child: SwitchListTile.adaptive(
            value: enabled,
            title: Text(t('settings.feeds.enabled')),
            onChanged: loading
                ? null
                : (value) => setState(() => enabled = value),
          ),
        ),
        if (error case final message?) ...[
          const SizedBox(height: 12),
          Semantics(
            liveRegion: true,
            child: Text(t(message), style: TextStyle(color: palette.error)),
          ),
        ],
        const SizedBox(height: 20),
        Row(
          children: [
            Expanded(
              child: OutlinedButton(
                style: OutlinedButton.styleFrom(
                  minimumSize: const Size(0, 44),
                  shape: shape,
                  backgroundColor: palette.panel,
                  foregroundColor: palette.ink,
                  side: BorderSide(color: palette.border),
                ),
                onPressed: loading ? null : back,
                child: Text(t('common.cancel')),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: FilledButton(
                style: FilledButton.styleFrom(
                  minimumSize: const Size(0, 44),
                  shape: shape,
                  backgroundColor: palette.action,
                  foregroundColor: StudyPalette.onAction,
                ),
                onPressed: loading ? null : save,
                child: Text(t('common.save')),
              ),
            ),
          ],
        ),
      ],
    );
  }

  Widget manager(Translate t, StudyPalette palette) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Card(
        margin: EdgeInsets.zero,
        elevation: 0,
        color: palette.panel,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12),
          side: BorderSide(color: palette.border),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 14),
          child: Column(
            children: [
              if (error case final message?)
                Semantics(liveRegion: true, child: Text(t(message))),
              for (final (index, item) in feeds.indexed) ...[
                if (index > 0) Divider(height: 1, color: palette.border),
                ListTile(
                  minTileHeight: 54,
                  contentPadding: EdgeInsets.zero,
                  focusNode: id == item['id'] ? returnFocus : null,
                  title: Text(
                    item['name'] as String,
                    style: const TextStyle(fontWeight: FontWeight.w600),
                    semanticsLabel: t('settings.feeds.edit_named', {
                      'name': item['name'] as String,
                    }),
                  ),
                  subtitle: item['enabled'] == true
                      ? null
                      : Text(t('settings.feeds.disabled')),
                  trailing: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(widget.languageName(item['lang'] as String)),
                      const SizedBox(width: 6),
                      const Icon(Icons.chevron_right, size: 18),
                    ],
                  ),
                  onTap: loading ? null : () => edit(item),
                ),
              ],
            ],
          ),
        ),
      ),
      const SizedBox(height: 20),
      Align(
        alignment: Alignment.centerLeft,
        child: FilledButton.tonal(
          focusNode: id == null ? returnFocus : null,
          style: FilledButton.styleFrom(
            minimumSize: const Size(0, 44),
            backgroundColor: palette.tint,
            foregroundColor: palette.accent,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(9),
            ),
          ),
          onPressed: loading ? null : () => edit(null),
          child: Text(t('settings.feeds.add')),
        ),
      ),
    ],
  );

  @override
  Widget build(BuildContext context) {
    final t = widget.t;
    final palette = StudyPalette.of(context);
    return SingleChildScrollView(
      key: ValueKey(editing),
      controller: editing ? null : listController,
      primary: false,
      child: Align(
        alignment: Alignment.topLeft,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 690),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  IconButton(
                    tooltip: t('common.back'),
                    onPressed: loading && editing ? null : back,
                    icon: const Icon(Icons.arrow_back),
                  ),
                  Expanded(
                    child: Text(
                      t(
                        editing
                            ? 'settings.feeds.edit'
                            : 'settings.news_sources',
                      ),
                      style: Theme.of(context).textTheme.headlineSmall,
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 18),
              if (editing) editor(t, palette) else manager(t, palette),
            ],
          ),
        ),
      ),
    );
  }
}
