import 'dart:convert';
import 'dart:js_interop';
import 'dart:math';

import 'package:flutter/services.dart';
import 'package:web/web.dart' as web;

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'bridge.dart';
import 'daily_study.dart' show Translate;
import 'language_picker.dart';

String? articleAccessMessage(String? code) => switch (code) {
  'article_access_required' => 'import.article.access_required',
  'public_access_denied' => 'import.article.access_denied',
  _ => null,
};

bool offersArticlePublisherLink(String? message) =>
    message == 'import.article.access_required' ||
    message == 'import.article.access_denied';

@JS('typologueEpub.open')
external JSPromise<_EpubBook> _openEpub(web.File file);

@JS('typologueEpub.maxArchiveBytes')
external int get _maxEpubBytes;

extension type _EpubBook(JSObject _) implements JSObject {
  external String get title;
  external String get author;
  external JSArray<_EpubChapter> get chapters;
  external JSPromise<JSString> chapter(int index);
}

extension type _EpubChapter(JSObject _) implements JSObject {
  external String get label;
  external String get path;
  external String? get publishedTitle;
}

class ArticleImport extends StatefulWidget {
  const ArticleImport({
    super.key,
    required this.t,
    required this.languages,
    required this.languageName,
    required this.initialLanguage,
    required this.allowUrl,
    required this.engine,
    required this.onCancel,
    required this.onImported,
    this.initialUrl,
    this.fetchImmediately = false,
    this.initialFeed,
    this.revision,
    this.initialTitle,
    this.initialText,
    this.focusBack = false,
  });

  final Translate t;
  final List<String> languages;
  final String Function(String) languageName;
  final String initialLanguage;
  final bool allowUrl;
  final Engine engine;
  final VoidCallback onCancel;
  final Future<void> Function(String, Json) onImported;
  final String? initialUrl;
  final bool fetchImmediately;
  final Json? initialFeed;
  final Json? revision;
  final String? initialTitle;
  final String? initialText;
  final bool focusBack;

  @override
  State<ArticleImport> createState() => _ArticleImportState();
}

class _ArticleImportState extends State<ArticleImport> {
  static const contentLimit = 16 * 1024;
  final random = Random.secure();
  final title = TextEditingController();
  final original = TextEditingController();
  final url = TextEditingController();
  final backFocus = FocusNode();
  final fileFocus = FocusNode();
  final chapterFocus = FocusNode();
  final submitFocus = FocusNode();
  web.HTMLInputElement? filePicker;
  web.File? file;
  _EpubBook? epub;
  int? chapter;
  String mode = 'text';
  late String language = widget.initialLanguage;
  String? error;
  String? requestId;
  bool busy = false;
  late Json? feed = widget.initialFeed;

  Uri? get publisherUrl {
    if (!offersArticlePublisherLink(error)) return null;
    final address = Uri.tryParse(url.text.trim());
    return address != null && address.scheme == 'https' && address.hasAuthority
        ? address
        : null;
  }

  @override
  void initState() {
    super.initState();
    title.text = widget.initialTitle ?? '';
    original.text = widget.initialText ?? '';
    final initial = widget.initialUrl;
    if (initial != null && widget.allowUrl) {
      mode = 'url';
      url.text = initial;
    }
    if (mode == 'url' && widget.fetchImmediately) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) submit(restoreFocus: widget.focusBack);
      });
    } else if (widget.focusBack) {
      focusAfterLayout(backFocus);
    }
  }

  @override
  void dispose() {
    filePicker?.remove();
    title.dispose();
    original.dispose();
    url.dispose();
    backFocus.dispose();
    fileFocus.dispose();
    chapterFocus.dispose();
    submitFocus.dispose();
    super.dispose();
  }

  void focusAfterLayout(FocusNode node) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !busy && node.context?.mounted == true) {
        node.requestFocus();
      }
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void changeInput() {
    requestId = null;
    error = null;
  }

  void chooseFile() {
    final picker = filePicker ??= createFilePicker();
    picker.value = '';
    picker.click();
  }

  web.HTMLInputElement createFilePicker() {
    final picker = web.HTMLInputElement()
      ..type = 'file'
      ..setAttribute('hidden', '')
      ..accept =
          '.txt,.md,.markdown,.epub,text/plain,text/markdown,application/epub+zip';
    void handleChoice(web.Event event) {
      if (!mounted || busy || mode != 'file') return;
      final selected = picker.files?.item(0);
      if (event.type == 'cancel' || selected == null) {
        focusAfterLayout(fileFocus);
      } else {
        prepareFile(selected);
      }
    }

    final listener = handleChoice.toJS;
    picker.addEventListener('change', listener);
    picker.addEventListener('cancel', listener);
    web.document.body?.append(picker);
    return picker;
  }

  Future<void> prepareFile(web.File selected) async {
    final isEpub = selected.name.toLowerCase().endsWith('.epub');
    _EpubBook? book;
    String? failureKey;
    if (isEpub) {
      if (selected.size > _maxEpubBytes) {
        failureKey = 'import.article.epub_too_large';
      } else {
        setState(() => busy = true);
        try {
          book = await _openEpub(selected).toDart;
        } catch (failure) {
          debugPrint(failure.toString());
          failureKey = 'import.article.epub_unreadable';
        }
      }
    } else if (!RegExp(
      r'\.(txt|md|markdown)$',
      caseSensitive: false,
    ).hasMatch(selected.name)) {
      failureKey = 'import.article.invalid_file';
    } else if (selected.size > contentLimit) {
      failureKey = 'import.article.too_large';
    }
    if (!mounted) return;
    setState(() {
      busy = false;
      if (failureKey == null) {
        file = selected;
        epub = book;
        chapter = null;
        changeInput();
      }
      error = failureKey;
    });
    focusAfterLayout(book == null ? fileFocus : chapterFocus);
  }

  Future<void> submit({bool? restoreFocus}) async {
    if (busy) return;
    final keyboard =
        restoreFocus ??
        FocusManager.instance.highlightMode == FocusHighlightMode.traditional;
    final text = original.text;
    final location = url.text.trim();
    if (mode == 'text' && text.trim().isEmpty ||
        mode == 'file' && (file == null || epub != null && chapter == null) ||
        mode == 'url' && location.isEmpty)
      return;
    if (mode == 'text' && utf8.encode(text).length > contentLimit) {
      setState(() => error = 'import.article.too_large');
      if (keyboard) focusAfterLayout(submitFocus);
      return;
    }
    setState(() {
      busy = true;
      error = null;
    });
    try {
      final Json source;
      switch (mode) {
        case 'file':
          final selected = file!;
          final book = epub;
          final index = chapter;
          if (book != null && index != null) {
            final chapter = book.chapters.toDart[index];
            source = {
              'kind': 'epub',
              'name': selected.name,
              'chapter': chapter.path,
              'xhtml': (await book.chapter(index).toDart).toDart,
              'chapterTitle': ?chapter.publishedTitle,
              if (book.author.isNotEmpty) 'publicationAuthor': book.author,
            };
          } else {
            final buffer = await selected.arrayBuffer().toDart;
            source = {
              'kind': 'file',
              'name': selected.name,
              'base64': base64Encode(buffer.toDart.asUint8List()),
            };
          }
        case 'url':
          source = feed == null
              ? {'kind': 'url', 'url': location}
              : {'kind': 'feed', ...feed!};
        default:
          source = {'kind': 'text', 'text': text};
      }
      if (!mounted) return;
      requestId ??= List.generate(
        16,
        (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
      ).join();
      final result = object(
        await widget.engine.call('importArticle', {
          'requestId': requestId,
          'language': language,
          if (mode == 'text') 'title': title.text,
          if (widget.revision != null) 'edit': widget.revision,
          'source': source,
        }),
      );
      if (mounted)
        await widget.onImported(language, object(result['selection']));
    } catch (failure) {
      debugPrint(failure.toString());
      final code = practiceFailureCode(failure);
      if (mounted)
        setState(
          () => error = switch (code) {
            'revision_changed' => 'import.article.revision_conflict',
            'article_offline_copy_removed' => 'discover.offline.removed',
            _ =>
              articleAccessMessage(code) ??
                  (mode == 'url'
                      ? 'import.article.url_error'
                      : 'import.article.invalid'),
          },
        );
      if (mounted && (mode == 'url' || keyboard)) focusAfterLayout(submitFocus);
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Widget modePicker(ThemeData theme) {
    final colors = theme.colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surface,
        border: Border.all(color: colors.outlineVariant),
        borderRadius: BorderRadius.circular(10),
      ),
      child: Padding(
        padding: const EdgeInsets.all(4),
        child: Row(
          children: [
            for (final (id, key) in [
              ('text', 'import.article.paste_text'),
              ('file', 'import.article.local_file'),
              if (widget.allowUrl) ('url', 'import.article.url'),
            ])
              Expanded(
                child: Semantics(
                  selected: mode == id,
                  child: TextButton(
                    style: TextButton.styleFrom(
                      backgroundColor: mode == id
                          ? colors.primaryContainer
                          : null,
                      foregroundColor: mode == id
                          ? colors.onPrimaryContainer
                          : colors.onSurfaceVariant,
                      minimumSize: const Size(0, 44),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 4,
                        vertical: 6,
                      ),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                    onPressed: busy
                        ? null
                        : () {
                            if (mode == id) return;
                            setState(() {
                              mode = id;
                              changeInput();
                            });
                          },
                    child: Text(widget.t(key), textAlign: TextAlign.center),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }

  Widget filePanel(ThemeData theme) => Card(
    margin: EdgeInsets.zero,
    semanticContainer: false,
    child: Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            widget.t('import.article.local_file'),
            style: theme.textTheme.titleMedium,
          ),
          const SizedBox(height: 6),
          Text(file?.name ?? widget.t('import.article.allowed_file_types')),
          const SizedBox(height: 10),
          OutlinedButton(
            focusNode: fileFocus,
            style: OutlinedButton.styleFrom(minimumSize: const Size(0, 44)),
            onPressed: busy ? null : chooseFile,
            child: Text(widget.t('import.article.choose_article_file')),
          ),
          if (epub case final book?) ...[
            const SizedBox(height: 12),
            if (book.title.isNotEmpty) Text(book.title),
            DropdownButtonFormField<int>(
              key: ValueKey(file),
              focusNode: chapterFocus,
              initialValue: chapter,
              isExpanded: true,
              hint: Text(widget.t('import.article.choose_chapter')),
              decoration: InputDecoration(
                labelText: widget.t('import.article.epub_chapter'),
              ),
              items: [
                for (final (index, item) in book.chapters.toDart.indexed)
                  DropdownMenuItem(
                    value: index,
                    child: Text(item.label, overflow: TextOverflow.ellipsis),
                  ),
              ],
              onChanged: busy
                  ? null
                  : (value) => setState(() {
                      chapter = value;
                      changeInput();
                    }),
            ),
          ],
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) => Focus(
    canRequestFocus: false,
    onKeyEvent: (_, event) {
      if (event is! KeyDownEvent ||
          event.logicalKey != LogicalKeyboardKey.escape ||
          busy ||
          [
            title,
            original,
            url,
          ].any((field) => !field.value.composing.isCollapsed)) {
        return KeyEventResult.ignored;
      }
      widget.onCancel();
      return KeyEventResult.handled;
    },
    child: importForm(context),
  );

  Widget importForm(BuildContext context) {
    final t = widget.t;
    final theme = Theme.of(context);
    final ready = switch (mode) {
      'text' => original.text.trim().isNotEmpty,
      'file' => file != null && (epub == null || chapter != null),
      _ => url.text.trim().isNotEmpty,
    };
    return Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 690),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                IconButton(
                  focusNode: backFocus,
                  tooltip: t('common.back'),
                  onPressed: busy ? null : widget.onCancel,
                  icon: const Icon(Icons.arrow_back),
                ),
                Expanded(
                  child: Text(
                    t(
                      widget.revision == null
                          ? 'import.article.title'
                          : 'import.article.edit',
                    ),
                    style: theme.textTheme.headlineSmall?.copyWith(
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            if (widget.revision != null)
              Text(t('import.article.edit_help'))
            else
              modePicker(theme),
            const SizedBox(height: 20),
            if (mode == 'text') ...[
              TextField(
                controller: title,
                enabled: !busy,
                onChanged: (_) => setState(changeInput),
                inputFormatters: [LengthLimitingTextInputFormatter(160)],
                decoration: InputDecoration(
                  labelText: t('import.article.article_title'),
                  border: const OutlineInputBorder(),
                ),
              ),
              const SizedBox(height: 16),
              TextField(
                controller: original,
                enabled: !busy,
                onChanged: (_) => setState(changeInput),
                minLines: 5,
                maxLines: 8,
                keyboardType: TextInputType.multiline,
                decoration: InputDecoration(
                  labelText: t('import.article.original'),
                  alignLabelWithHint: true,
                  border: const OutlineInputBorder(),
                ),
              ),
            ] else if (mode == 'url')
              TextField(
                controller: url,
                enabled: !busy,
                onChanged: (_) => setState(() {
                  feed = null;
                  changeInput();
                }),
                keyboardType: TextInputType.url,
                inputFormatters: [LengthLimitingTextInputFormatter(2048)],
                decoration: InputDecoration(
                  labelText: t('import.article.url'),
                  border: const OutlineInputBorder(),
                ),
              ),
            if (widget.revision == null) ...[
              if (mode != 'file') const SizedBox(height: 16),
              LanguagePickerField(
                t: t,
                languageName: widget.languageName,
                value: language,
                choices: widget.languages,
                expanded: true,
                onChanged: busy
                    ? null
                    : (value) => setState(() {
                        language = value;
                        feed = null;
                        changeInput();
                      }),
              ),
            ],
            if (mode == 'file') ...[
              const SizedBox(height: 20),
              filePanel(theme),
            ],
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(top: 12),
                child: Semantics(
                  liveRegion: true,
                  child: Text(
                    t(error!),
                    style: TextStyle(color: theme.colorScheme.error),
                  ),
                ),
              ),
            if (publisherUrl case final address?)
              TextButton(
                onPressed: () => web.window.open(
                  address.toString(),
                  '_blank',
                  'noopener,noreferrer',
                ),
                child: Text(t('import.article.open_publisher')),
              ),
            const SizedBox(height: 20),
            Row(
              spacing: 12,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  child: OutlinedButton(
                    style: OutlinedButton.styleFrom(
                      minimumSize: const Size(0, 44),
                      visualDensity: VisualDensity.standard,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(9),
                      ),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 6,
                      ),
                    ),
                    onPressed: busy ? null : widget.onCancel,
                    child: Text(
                      t('common.cancel'),
                      textAlign: TextAlign.center,
                    ),
                  ),
                ),
                Expanded(
                  child: FilledButton(
                    focusNode: submitFocus,
                    style: FilledButton.styleFrom(
                      minimumSize: const Size(0, 44),
                      visualDensity: VisualDensity.standard,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(9),
                      ),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 6,
                      ),
                    ),
                    onPressed: busy || !ready ? null : submit,
                    child: Text(
                      t(
                        busy
                            ? 'draft.loading'
                            : widget.revision != null
                            ? 'import.article.save_revision'
                            : mode == 'url'
                            ? 'import.article.fetch'
                            : 'import.article.title',
                      ),
                      textAlign: TextAlign.center,
                    ),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
