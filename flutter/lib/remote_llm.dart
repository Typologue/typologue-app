import 'dart:async';

// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:web/web.dart' as web;

import 'appearance.dart';
import 'bridge.dart';
import 'daily_study.dart' show Translate;

const List<String> remoteProtocols = [
  'openai_compatible',
  'anthropic',
  'gemini',
];

const List<String> reasoningLevels = ['off', 'minimal', 'low', 'medium', 'high'];

const Map<String, ({String baseUrl, String defaultModel})> protocolPresets = {
  'openai_compatible': (
    baseUrl: 'https://api.openai.com/v1',
    defaultModel: 'gpt-5.4-mini',
  ),
  'anthropic': (
    baseUrl: 'https://api.anthropic.com/v1',
    defaultModel: 'claude-sonnet-4-6',
  ),
  'gemini': (
    baseUrl: 'https://generativelanguage.googleapis.com/v1beta',
    defaultModel: 'gemini-2.5-flash',
  ),
};

class TaskRouteMeta {
  const TaskRouteMeta({
    required this.key,
    required this.labelKey,
    required this.localMode,
    required this.localLabelKey,
  });

  final String key;
  final String labelKey;
  final String localMode;
  final String localLabelKey;
}

const List<TaskRouteMeta> taskRouteMetaList = [
  TaskRouteMeta(
    key: 'sentenceTranslation',
    labelKey: 'llm.routing.task.sentence_translation',
    localMode: 'auto_local',
    localLabelKey: 'llm.routing.source.local_auto',
  ),
  TaskRouteMeta(
    key: 'articleSummary',
    labelKey: 'llm.routing.task.article_summary',
    localMode: 'local_llm',
    localLabelKey: 'llm.routing.source.local_llm',
  ),
  TaskRouteMeta(
    key: 'contextualAnalysis',
    labelKey: 'llm.routing.task.contextual_analysis',
    localMode: 'local_llm',
    localLabelKey: 'llm.routing.source.local_llm',
  ),
  TaskRouteMeta(
    key: 'segmentationTokenization',
    labelKey: 'llm.routing.task.segmentation_tokenization',
    localMode: 'local_rules',
    localLabelKey: 'llm.routing.source.local_rules',
  ),
  TaskRouteMeta(
    key: 'wordSpelling',
    labelKey: 'llm.routing.task.word_spelling',
    localMode: 'local_dictionary',
    localLabelKey: 'llm.routing.source.local_dictionary',
  ),
];

Json defaultRoutingConfig() => {
  'fallbackToLocal': true,
  'localAgentWebLookup': false,
  'routes': {
    for (final item in taskRouteMetaList)
      item.key: {'kind': 'local', 'localMode': item.localMode},
  },
};

bool isCustomRouting(Json? config) {
  if (config == null) return false;
  final routes = config['routes'];
  if (routes is! Map) return false;
  for (final value in routes.values) {
    if (value is Map && value['kind'] == 'remote') return true;
  }
  return false;
}

class RemoteLlmWorkspace extends StatefulWidget {
  const RemoteLlmWorkspace({
    super.key,
    required this.engine,
    required this.t,
    required this.screen,
    required this.compact,
    required this.onNavigate,
    required this.onBack,
    required this.onChanged,
  });

  final Engine engine;
  final Translate t;
  final String screen;
  final bool compact;
  final void Function(String screen) onNavigate;
  final VoidCallback onBack;
  final void Function(List<Json> profiles, Json routing) onChanged;

  @override
  State<RemoteLlmWorkspace> createState() => _RemoteLlmWorkspaceState();
}

class _RemoteLlmWorkspaceState extends State<RemoteLlmWorkspace> {
  List<Json> profiles = const [];
  Json routing = defaultRoutingConfig();
  bool loading = true;
  bool busy = false;
  String statusMessage = '';
  bool statusError = false;

  // Editor state
  String editId = '';
  bool isNew = true;
  String protocol = 'openai_compatible';
  String authMode = 'api_key';
  String reasoningControl = 'off';
  bool enabled = true;
  String credentialStatus = 'missing';
  String? credentialHint;
  List<String> models = [];
  String editorReturn = 'api-profiles';

  final nameCtrl = TextEditingController();
  final apiKeyCtrl = TextEditingController();
  final baseUrlCtrl = TextEditingController();
  final defaultModelCtrl = TextEditingController();
  final timeoutCtrl = TextEditingController(text: '20');
  final maxTokensCtrl = TextEditingController(text: '512');
  final oauthClientIdCtrl = TextEditingController();
  final oauthAuthorizeUrlCtrl = TextEditingController();
  final oauthTokenUrlCtrl = TextEditingController();
  final oauthDeviceCodeUrlCtrl = TextEditingController();
  final oauthScopesCtrl = TextEditingController();

  final Map<String, TextEditingController> routeModelCtrls = {
    for (final item in taskRouteMetaList) item.key: TextEditingController(),
  };

  Json? authSession;
  Timer? authTimer;

  @override
  void initState() {
    super.initState();
    if (widget.screen == 'api-profile-editor') {
      _resetEditorNew();
    }
    unawaited(_refresh());
  }

  @override
  void didUpdateWidget(covariant RemoteLlmWorkspace oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.screen != widget.screen) {
      _stopAuthPolling();
      statusMessage = '';
      statusError = false;
      unawaited(_refresh());
    }
  }

  @override
  void dispose() {
    _stopAuthPolling();
    nameCtrl.dispose();
    apiKeyCtrl.dispose();
    baseUrlCtrl.dispose();
    defaultModelCtrl.dispose();
    timeoutCtrl.dispose();
    maxTokensCtrl.dispose();
    oauthClientIdCtrl.dispose();
    oauthAuthorizeUrlCtrl.dispose();
    oauthTokenUrlCtrl.dispose();
    oauthDeviceCodeUrlCtrl.dispose();
    oauthScopesCtrl.dispose();
    for (final ctrl in routeModelCtrls.values) {
      ctrl.dispose();
    }
    super.dispose();
  }

  void _stopAuthPolling() {
    authTimer?.cancel();
    authTimer = null;
    authSession = null;
  }

  void _resetEditorNew() {
    final preset = protocolPresets['openai_compatible']!;
    editId = '';
    isNew = true;
    protocol = 'openai_compatible';
    authMode = 'api_key';
    reasoningControl = 'off';
    enabled = true;
    credentialStatus = 'missing';
    credentialHint = null;
    models = [];
    nameCtrl.text = '';
    apiKeyCtrl.text = '';
    baseUrlCtrl.text = preset.baseUrl;
    defaultModelCtrl.text = preset.defaultModel;
    timeoutCtrl.text = '20';
    maxTokensCtrl.text = '512';
    oauthClientIdCtrl.text = '';
    oauthAuthorizeUrlCtrl.text = '';
    oauthTokenUrlCtrl.text = '';
    oauthDeviceCodeUrlCtrl.text = '';
    oauthScopesCtrl.text = '';
  }

  void _loadEditorFromProfile(Json profile) {
    editId = profile['id'] as String? ?? '';
    isNew = editId.isEmpty;
    protocol = profile['protocol'] as String? ?? 'openai_compatible';
    authMode = profile['authMode'] as String? ?? 'api_key';
    reasoningControl = profile['reasoningControl'] as String? ?? 'off';
    enabled = profile['enabled'] != false;
    credentialStatus = profile['credentialStatus'] as String? ?? 'missing';
    credentialHint = profile['credentialHint'] as String?;
    final rawModels = profile['models'];
    models = rawModels is List
        ? rawModels.map((e) => e.toString()).where((e) => e.isNotEmpty).toList()
        : [];
    nameCtrl.text = profile['name'] as String? ?? '';
    apiKeyCtrl.text = '';
    baseUrlCtrl.text = profile['baseUrl'] as String? ?? '';
    defaultModelCtrl.text = profile['defaultModel'] as String? ?? '';
    final timeoutMs = (profile['timeoutMs'] as num?)?.toInt() ?? 20000;
    timeoutCtrl.text = (timeoutMs / 1000).round().toString();
    final maxTokens = (profile['maxOutputTokens'] as num?)?.toInt() ?? 512;
    maxTokensCtrl.text = maxTokens.toString();
    final oauth = profile['oauthConfig'];
    if (oauth is Map) {
      oauthClientIdCtrl.text = oauth['clientId'] as String? ?? '';
      oauthAuthorizeUrlCtrl.text = oauth['authorizeUrl'] as String? ?? '';
      oauthTokenUrlCtrl.text = oauth['tokenUrl'] as String? ?? '';
      oauthDeviceCodeUrlCtrl.text = oauth['deviceCodeUrl'] as String? ?? '';
      final scopes = oauth['scopes'];
      oauthScopesCtrl.text = scopes is List ? scopes.join(' ') : '';
    } else {
      oauthClientIdCtrl.text = '';
      oauthAuthorizeUrlCtrl.text = '';
      oauthTokenUrlCtrl.text = '';
      oauthDeviceCodeUrlCtrl.text = '';
      oauthScopesCtrl.text = '';
    }
  }

  void _syncRouteModelControllers() {
    final routes = routing['routes'] is Map
        ? object(routing['routes'])
        : <String, dynamic>{};
    for (final meta in taskRouteMetaList) {
      final entry = routes[meta.key];
      String text = '';
      if (entry is Map && entry['kind'] == 'remote') {
        final pid = entry['profileId'] as String? ?? '';
        final prof = profiles.where((p) => p['id'] == pid).firstOrNull;
        text =
            (entry['model'] as String?) ??
            (prof?['defaultModel'] as String?) ??
            '';
      }
      final ctrl = routeModelCtrls[meta.key]!;
      if (ctrl.text != text) {
        ctrl.text = text;
      }
    }
  }

  Future<void> _refresh() async {
    try {
      final results = await Future.wait([
        widget.engine.call('listRemoteProviderProfiles', {}),
        widget.engine.call('getTaskModelRoutes', {}),
      ]);
      final nextProfiles = objects(results[0]);
      final nextRouting = object(results[1]);
      if (!mounted) return;
      setState(() {
        profiles = nextProfiles;
        routing = nextRouting;
        loading = false;
        _syncRouteModelControllers();
      });
      widget.onChanged(nextProfiles, nextRouting);
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        loading = false;
        statusError = true;
        statusMessage = failure.toString();
      });
    }
  }

  Json _buildProfileInput() {
    final defaultModel = defaultModelCtrl.text.trim();
    final uniqueModels = <String>{
      if (defaultModel.isNotEmpty) defaultModel,
      ...models,
    }.toList();
    final timeoutSec = int.tryParse(timeoutCtrl.text.trim()) ?? 20;
    final timeoutMs = (timeoutSec * 1000).clamp(5000, 120000);
    final maxTokens = (int.tryParse(maxTokensCtrl.text.trim()) ?? 512).clamp(
      64,
      4096,
    );
    final scopes = oauthScopesCtrl.text
        .split(RegExp(r'[\s,]+'))
        .map((s) => s.trim())
        .where((s) => s.isNotEmpty)
        .toList();
    final hasOAuth =
        authMode == 'subscription_oauth' &&
        oauthClientIdCtrl.text.trim().isNotEmpty &&
        oauthTokenUrlCtrl.text.trim().isNotEmpty;

    return {
      if (editId.isNotEmpty) 'id': editId,
      'name': nameCtrl.text.trim(),
      'protocol': protocol,
      'authMode': authMode,
      'baseUrl': baseUrlCtrl.text.trim(),
      'defaultModel': defaultModel,
      'models': uniqueModels,
      'reasoningControl': reasoningControl,
      'timeoutMs': timeoutMs,
      'maxOutputTokens': maxTokens,
      'enabled': enabled,
      'oauthConfig': hasOAuth
          ? {
              'clientId': oauthClientIdCtrl.text.trim(),
              'authorizeUrl': oauthAuthorizeUrlCtrl.text.trim().isEmpty
                  ? null
                  : oauthAuthorizeUrlCtrl.text.trim(),
              'tokenUrl': oauthTokenUrlCtrl.text.trim(),
              'deviceCodeUrl': oauthDeviceCodeUrlCtrl.text.trim().isEmpty
                  ? null
                  : oauthDeviceCodeUrlCtrl.text.trim(),
              'scopes': scopes,
            }
          : null,
    };
  }

  Future<Json> _ensureSavedDraft() async {
    final payload = <String, dynamic>{'profile': _buildProfileInput()};
    final key = apiKeyCtrl.text.trim();
    if (authMode == 'api_key' && key.isNotEmpty) {
      payload['apiKey'] = key;
    }
    final saved = object(
      await widget.engine.call('saveRemoteProviderProfile', payload),
    );
    _loadEditorFromProfile(saved);
    return saved;
  }

  Future<void> _saveProfile() async {
    if (busy) return;
    setState(() {
      busy = true;
      statusMessage = '';
      statusError = false;
    });
    try {
      await _ensureSavedDraft();
      await _refresh();
      if (!mounted) return;
      widget.onNavigate(editorReturn);
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _deleteProfile() async {
    if (busy || isNew || editId.isEmpty) return;
    setState(() => busy = true);
    try {
      await widget.engine.call('deleteRemoteProviderProfile', {
        'profileId': editId,
      });
      _stopAuthPolling();
      await _refresh();
      if (!mounted) return;
      widget.onNavigate('api-profiles');
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _testProfile() async {
    if (busy) return;
    setState(() {
      busy = true;
      statusError = false;
      statusMessage = widget.t('llm.profile.testing');
    });
    try {
      final saved = await _ensureSavedDraft();
      final model = (saved['defaultModel'] as String?) ?? '';
      final result = object(
        await widget.engine.call('testRemoteProviderProfile', {
          'profileId': saved['id'],
          if (model.isNotEmpty) 'model': model,
        }),
      );
      await _refresh();
      if (!mounted) return;
      final ok =
          result['ok'] == true && result['structuredOutputVerified'] == true;
      setState(() {
        statusError = !ok;
        statusMessage = ok
            ? widget.t('llm.profile.test_ok', {'ms': result['latencyMs'] ?? 0})
            : widget.t('llm.profile.test_failed', {
                'reason': result['error'] ?? 'structured output mismatch',
              });
      });
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = widget.t('llm.profile.test_failed', {
          'reason': failure.toString(),
        });
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _fetchModels() async {
    if (busy) return;
    setState(() {
      busy = true;
      statusMessage = '';
      statusError = false;
    });
    try {
      final saved = await _ensureSavedDraft();
      final res = object(
        await widget.engine.call('fetchRemoteProviderModels', {
          'profileId': saved['id'],
        }),
      );
      final fetched = (res['models'] as List? ?? const [])
          .map((e) => e.toString())
          .where((e) => e.isNotEmpty)
          .toList();
      if (mounted) {
        setState(() {
          models = fetched;
          if (defaultModelCtrl.text.trim().isEmpty && fetched.isNotEmpty) {
            defaultModelCtrl.text = fetched.first;
          }
        });
      }
      await _refresh();
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _startOAuth() async {
    if (busy) return;
    setState(() {
      busy = true;
      statusMessage = '';
      statusError = false;
    });
    try {
      final saved = await _ensureSavedDraft();
      final started = object(
        await widget.engine.call('startProviderSubscriptionAuth', {
          'profileId': saved['id'],
        }),
      );
      if (!mounted) return;
      final authorizeUrl = started['authorizeUrl'] as String? ?? '';
      if (authorizeUrl.isNotEmpty) {
        web.window.open(authorizeUrl, '_blank', 'noopener,noreferrer');
      }
      final sessionId = started['authSessionId'] as String? ?? '';
      setState(() => authSession = started);
      authTimer?.cancel();
      authTimer = Timer.periodic(
        const Duration(milliseconds: 1500),
        (_) => unawaited(_pollOAuth(sessionId)),
      );
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _pollOAuth(String sessionId) async {
    try {
      final res = object(
        await widget.engine.call('pollProviderSubscriptionAuth', {
          'authSessionId': sessionId,
        }),
      );
      final status = res['status'] as String? ?? '';
      if (status == 'completed') {
        _stopAuthPolling();
        if (res['profile'] is Map) {
          _loadEditorFromProfile(object(res['profile']));
        }
        await _refresh();
      } else if (status == 'expired' || status == 'failed') {
        _stopAuthPolling();
        if (!mounted) return;
        setState(() {
          statusError = true;
          statusMessage = (res['error'] as String?) ?? status;
        });
      }
    } catch (failure) {
      _stopAuthPolling();
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    }
  }

  Future<void> _signOutOAuth() async {
    if (busy || isNew || editId.isEmpty) return;
    setState(() => busy = true);
    try {
      final updated = object(
        await widget.engine.call('signOutProviderSubscription', {
          'profileId': editId,
        }),
      );
      _loadEditorFromProfile(updated);
      await _refresh();
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _persistRouting(Json next) async {
    try {
      final saved = object(await widget.engine.call('saveTaskModelRoutes', next));
      if (!mounted) return;
      setState(() {
        routing = saved;
        _syncRouteModelControllers();
      });
      widget.onChanged(profiles, saved);
    } catch (failure) {
      if (!mounted) return;
      setState(() {
        statusError = true;
        statusMessage = failure.toString();
      });
    }
  }

  Widget _card(BuildContext context, Widget child, {EdgeInsets? padding}) {
    final palette = StudyPalette.of(context);
    return Container(
      width: double.infinity,
      padding: padding ?? const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: palette.panel,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: palette.border),
      ),
      child: child,
    );
  }

  Widget _header(BuildContext context, String titleText, VoidCallback onBack) {
    final palette = StudyPalette.of(context);
    return Row(
      children: [
        IconButton(
          onPressed: onBack,
          tooltip: widget.t('common.back'),
          icon: const Icon(Icons.arrow_back, size: 20),
          color: palette.ink,
        ),
        const SizedBox(width: 4),
        Expanded(
          child: Text(
            titleText,
            style: TextStyle(
              fontSize: 22,
              fontWeight: FontWeight.w600,
              color: palette.ink,
            ),
          ),
        ),
      ],
    );
  }

  Color _statusColor(StudyPalette palette, String status) {
    if (status == 'configured' || status == 'signed_in') return palette.success;
    if (status == 'expired') return palette.error;
    return palette.quiet;
  }

  Widget _buildProfiles(BuildContext context) {
    final palette = StudyPalette.of(context);
    final t = widget.t;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _header(context, t('llm.profiles.title'), widget.onBack),
        const SizedBox(height: 14),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 760),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (profiles.isEmpty)
                _card(
                  context,
                  Text(
                    t('llm.profiles.empty'),
                    style: TextStyle(color: palette.quiet, fontSize: 14),
                  ),
                )
              else
                _card(
                  context,
                  Column(
                    children: ListTile.divideTiles(
                      color: palette.border,
                      tiles: profiles.map((profile) {
                        final proto = profile['protocol'] as String? ?? '';
                        final model = profile['defaultModel'] as String? ?? '';
                        final reasoning =
                            profile['reasoningControl'] as String? ?? 'off';
                        final status =
                            profile['credentialStatus'] as String? ?? 'missing';
                        return ListTile(
                          contentPadding: const EdgeInsets.symmetric(
                            horizontal: 4,
                            vertical: 2,
                          ),
                          title: Text(
                            profile['name'] as String? ?? '',
                            style: TextStyle(
                              fontWeight: FontWeight.w600,
                              color: palette.ink,
                              fontSize: 15,
                            ),
                          ),
                          subtitle: Text(
                            '${t('llm.profile.protocol.$proto')} \u00b7 $model \u00b7 ${t('llm.profile.reasoning')}: ${t('llm.profile.reasoning.$reasoning')}',
                            style: TextStyle(
                              color: palette.quiet,
                              fontSize: 12.5,
                            ),
                          ),
                          trailing: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Text(
                                t('llm.profile.status.$status'),
                                style: TextStyle(
                                  fontSize: 12.5,
                                  fontWeight: FontWeight.w600,
                                  color: _statusColor(palette, status),
                                ),
                              ),
                              const SizedBox(width: 6),
                              const Icon(Icons.chevron_right, size: 18),
                            ],
                          ),
                          onTap: () {
                            editorReturn = 'api-profiles';
                            _loadEditorFromProfile(profile);
                            statusMessage = '';
                            statusError = false;
                            widget.onNavigate('api-profile-editor');
                          },
                        );
                      }),
                    ).toList(),
                  ),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 14,
                    vertical: 6,
                  ),
                ),
              const SizedBox(height: 14),
              Wrap(
                spacing: 10,
                runSpacing: 10,
                children: [
                  FilledButton(
                    onPressed: () {
                      editorReturn = 'api-profiles';
                      _resetEditorNew();
                      statusMessage = '';
                      statusError = false;
                      widget.onNavigate('api-profile-editor');
                    },
                    child: Text(t('llm.profiles.add')),
                  ),
                  OutlinedButton(
                    onPressed: () => widget.onNavigate('model-routing'),
                    child: Text(t('llm.profiles.routing_link')),
                  ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _fieldLabel(BuildContext context, String labelText, Widget field) {
    final palette = StudyPalette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          labelText,
          style: TextStyle(
            fontSize: 13,
            fontWeight: FontWeight.w500,
            color: palette.quiet,
          ),
        ),
        const SizedBox(height: 6),
        field,
      ],
    );
  }

  Widget _dropdownBox<T>(
    BuildContext context, {
    required T value,
    required List<DropdownMenuItem<T>> items,
    required ValueChanged<T?> onChanged,
  }) {
    final palette = StudyPalette.of(context);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      decoration: BoxDecoration(
        color: palette.panel,
        borderRadius: BorderRadius.circular(9),
        border: Border.all(color: palette.border),
      ),
      child: DropdownButtonHideUnderline(
        child: DropdownButton<T>(
          isExpanded: true,
          value: value,
          dropdownColor: palette.panel,
          style: Theme.of(context).textTheme.bodyMedium?.copyWith(
            color: palette.ink,
            fontSize: 14,
          ),
          items: items,
          onChanged: onChanged,
        ),
      ),
    );
  }

  Widget _buildEditor(BuildContext context) {
    final palette = StudyPalette.of(context);
    final t = widget.t;
    final titleKey = isNew
        ? 'llm.profile.create_title'
        : 'llm.profile.editor_title';
    final nameField = _fieldLabel(
      context,
      t('llm.profile.name'),
      TextField(
        controller: nameCtrl,
        maxLength: 80,
        decoration: const InputDecoration(
          counterText: '',
          isDense: true,
          contentPadding: EdgeInsets.symmetric(horizontal: 12, vertical: 11),
        ),
      ),
    );
    final protocolField = _fieldLabel(
      context,
      t('llm.profile.protocol'),
      _dropdownBox<String>(
        context,
        value: protocol,
        items: remoteProtocols
            .map(
              (p) => DropdownMenuItem(
                value: p,
                child: Text(t('llm.profile.protocol.$p')),
              ),
            )
            .toList(),
        onChanged: (next) {
          if (next == null) return;
          final prevPreset = protocolPresets[protocol]!;
          final nextPreset = protocolPresets[next]!;
          setState(() {
            protocol = next;
            if (isNew || baseUrlCtrl.text.trim() == prevPreset.baseUrl) {
              baseUrlCtrl.text = nextPreset.baseUrl;
            }
            if (isNew ||
                defaultModelCtrl.text.trim() == prevPreset.defaultModel) {
              defaultModelCtrl.text = nextPreset.defaultModel;
            }
          });
        },
      ),
    );

    final credentialSection = authMode == 'api_key'
        ? _fieldLabel(
            context,
            t('llm.profile.api_key'),
            TextField(
              controller: apiKeyCtrl,
              obscureText: true,
              decoration: InputDecoration(
                isDense: true,
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 11,
                ),
                hintText:
                    credentialHint ?? t('llm.profile.api_key_placeholder'),
              ),
            ),
          )
        : _card(
            context,
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 12,
                  runSpacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  alignment: WrapAlignment.spaceBetween,
                  children: [
                    Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          t('llm.profile.subscription_account'),
                          style: TextStyle(
                            fontWeight: FontWeight.w600,
                            color: palette.ink,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          '${t('llm.profile.status.$credentialStatus')}${credentialHint != null ? ' \u00b7 $credentialHint' : ''}',
                          style: TextStyle(
                            fontSize: 12.5,
                            color: _statusColor(palette, credentialStatus),
                          ),
                        ),
                      ],
                    ),
                    Wrap(
                      spacing: 8,
                      children: [
                        FilledButton(
                          onPressed: busy ? null : () => unawaited(_startOAuth()),
                          child: Text(t('llm.profile.sign_in')),
                        ),
                        if (credentialStatus == 'signed_in' ||
                            credentialStatus == 'expired')
                          OutlinedButton(
                            onPressed: busy
                                ? null
                                : () => unawaited(_signOutOAuth()),
                            child: Text(t('llm.profile.sign_out')),
                          ),
                      ],
                    ),
                  ],
                ),
                if (authSession != null) ...[
                  const SizedBox(height: 10),
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(10),
                    decoration: BoxDecoration(
                      color: palette.raised,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: palette.border),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        SelectableText(
                          authSession!['authorizeUrl'] as String? ?? '',
                          style: TextStyle(color: palette.accent, fontSize: 12),
                        ),
                        if (authSession!['userCode'] case final String code
                            when code.isNotEmpty) ...[
                          const SizedBox(height: 4),
                          SelectableText(
                            code,
                            style: TextStyle(
                              fontWeight: FontWeight.w700,
                              fontSize: 16,
                              letterSpacing: 1.5,
                              color: palette.ink,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ],
                const SizedBox(height: 12),
                _responsiveRow(
                  context,
                  _fieldLabel(
                    context,
                    'Client ID',
                    TextField(
                      controller: oauthClientIdCtrl,
                      decoration: const InputDecoration(
                        isDense: true,
                        contentPadding: EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 10,
                        ),
                      ),
                    ),
                  ),
                  _fieldLabel(
                    context,
                    'Token URL',
                    TextField(
                      controller: oauthTokenUrlCtrl,
                      decoration: const InputDecoration(
                        isDense: true,
                        contentPadding: EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 10,
                        ),
                      ),
                    ),
                  ),
                ),
                const SizedBox(height: 10),
                _responsiveRow(
                  context,
                  _fieldLabel(
                    context,
                    'Authorize URL',
                    TextField(
                      controller: oauthAuthorizeUrlCtrl,
                      decoration: const InputDecoration(
                        isDense: true,
                        contentPadding: EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 10,
                        ),
                      ),
                    ),
                  ),
                  _fieldLabel(
                    context,
                    'Device Code URL',
                    TextField(
                      controller: oauthDeviceCodeUrlCtrl,
                      decoration: const InputDecoration(
                        isDense: true,
                        contentPadding: EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 10,
                        ),
                      ),
                    ),
                  ),
                ),
                const SizedBox(height: 10),
                _fieldLabel(
                  context,
                  'Scopes',
                  TextField(
                    controller: oauthScopesCtrl,
                    decoration: const InputDecoration(
                      isDense: true,
                      contentPadding: EdgeInsets.symmetric(
                        horizontal: 12,
                        vertical: 10,
                      ),
                    ),
                  ),
                ),
              ],
            ),
            padding: const EdgeInsets.all(14),
          );

    final reasoningField = _fieldLabel(
      context,
      t('llm.profile.reasoning'),
      _dropdownBox<String>(
        context,
        value: reasoningControl,
        items: reasoningLevels
            .map(
              (lvl) => DropdownMenuItem(
                value: lvl,
                child: Text(t('llm.profile.reasoning.$lvl')),
              ),
            )
            .toList(),
        onChanged: (next) {
          if (next != null) setState(() => reasoningControl = next);
        },
      ),
    );
    final timeoutField = _fieldLabel(
      context,
      t('llm.profile.timeout'),
      TextField(
        controller: timeoutCtrl,
        keyboardType: TextInputType.number,
        decoration: const InputDecoration(
          isDense: true,
          contentPadding: EdgeInsets.symmetric(horizontal: 12, vertical: 11),
        ),
      ),
    );
    final maxTokensField = _fieldLabel(
      context,
      t('llm.profile.max_tokens'),
      TextField(
        controller: maxTokensCtrl,
        keyboardType: TextInputType.number,
        decoration: const InputDecoration(
          isDense: true,
          contentPadding: EdgeInsets.symmetric(horizontal: 12, vertical: 11),
        ),
      ),
    );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _header(context, t(titleKey), () {
          _stopAuthPolling();
          widget.onNavigate(editorReturn);
        }),
        const SizedBox(height: 10),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 760),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _responsiveRow(context, nameField, protocolField),
              const SizedBox(height: 10),
              _fieldLabel(
                context,
                t('llm.profile.auth_mode'),
                SegmentedButton<String>(
                  segments: [
                    ButtonSegment(
                      value: 'api_key',
                      label: Text(t('llm.profile.auth.api_key')),
                    ),
                    ButtonSegment(
                      value: 'subscription_oauth',
                      label: Text(t('llm.profile.auth.subscription_oauth')),
                    ),
                  ],
                  selected: {authMode},
                  onSelectionChanged: (selection) {
                    if (selection.isNotEmpty) {
                      setState(() => authMode = selection.first);
                    }
                  },
                ),
              ),
              const SizedBox(height: 10),
              credentialSection,
              const SizedBox(height: 10),
              _fieldLabel(
                context,
                t('llm.profile.base_url'),
                TextField(
                  controller: baseUrlCtrl,
                  decoration: const InputDecoration(
                    isDense: true,
                    contentPadding: EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 10,
                    ),
                  ),
                ),
              ),
              const SizedBox(height: 10),
              Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Expanded(
                    child: _fieldLabel(
                      context,
                      t('llm.profile.default_model'),
                      TextField(
                        controller: defaultModelCtrl,
                        decoration: const InputDecoration(
                          isDense: true,
                          contentPadding: EdgeInsets.symmetric(
                            horizontal: 12,
                            vertical: 10,
                          ),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 10),
                  OutlinedButton(
                    onPressed: busy ? null : () => unawaited(_fetchModels()),
                    child: Text(t('llm.profile.fetch_models')),
                  ),
                ],
              ),
              if (models.isNotEmpty) ...[
                const SizedBox(height: 6),
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: models.take(8).map((m) {
                    final selected = defaultModelCtrl.text.trim() == m;
                    return ChoiceChip(
                      label: Text(m, style: const TextStyle(fontSize: 12)),
                      selected: selected,
                      onSelected: (_) {
                        setState(() => defaultModelCtrl.text = m);
                      },
                    );
                  }).toList(),
                ),
              ],
              const SizedBox(height: 10),
              if (widget.compact) ...[
                reasoningField,
                const SizedBox(height: 10),
                Row(
                  children: [
                    Expanded(child: timeoutField),
                    const SizedBox(width: 12),
                    Expanded(child: maxTokensField),
                  ],
                ),
              ] else
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(child: reasoningField),
                    const SizedBox(width: 12),
                    Expanded(child: timeoutField),
                    const SizedBox(width: 12),
                    Expanded(child: maxTokensField),
                  ],
                ),
              const SizedBox(height: 10),
              _card(
                context,
                SwitchListTile(
                  dense: true,
                  contentPadding: EdgeInsets.zero,
                  title: Text(
                    t('llm.profile.enabled'),
                    style: TextStyle(color: palette.ink, fontSize: 14),
                  ),
                  value: enabled,
                  onChanged: (v) => setState(() => enabled = v),
                ),
                padding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 0,
                ),
              ),
              if (statusMessage.isNotEmpty) ...[
                const SizedBox(height: 8),
                Text(
                  statusMessage,
                  style: TextStyle(
                    fontSize: 13,
                    fontWeight: FontWeight.w500,
                    color: statusError ? palette.error : palette.success,
                  ),
                ),
              ],
              const SizedBox(height: 10),
              Wrap(
                spacing: 10,
                runSpacing: 10,
                alignment: WrapAlignment.spaceBetween,
                children: [
                  Wrap(
                    spacing: 10,
                    children: [
                      OutlinedButton(
                        onPressed: busy ? null : () => unawaited(_testProfile()),
                        child: Text(t('llm.profile.test')),
                      ),
                      if (!isNew)
                        OutlinedButton(
                          style: OutlinedButton.styleFrom(
                            foregroundColor: palette.error,
                          ),
                          onPressed: busy
                              ? null
                              : () => unawaited(_deleteProfile()),
                          child: Text(t('llm.profile.delete')),
                        ),
                    ],
                  ),
                  Wrap(
                    spacing: 10,
                    children: [
                      OutlinedButton(
                        onPressed: busy
                            ? null
                            : () {
                                _stopAuthPolling();
                                widget.onNavigate(editorReturn);
                              },
                        child: Text(t('common.cancel')),
                      ),
                      FilledButton(
                        onPressed: busy ? null : () => unawaited(_saveProfile()),
                        child: Text(t('common.save')),
                      ),
                    ],
                  ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _responsiveRow(BuildContext context, Widget left, Widget right) {
    if (widget.compact) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [left, const SizedBox(height: 12), right],
      );
    }
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(child: left),
        const SizedBox(width: 12),
        Expanded(child: right),
      ],
    );
  }

  Widget _buildRouting(BuildContext context) {
    final palette = StudyPalette.of(context);
    final t = widget.t;
    final enabledProfiles = profiles
        .where((p) => p['enabled'] != false)
        .toList();
    final routes = routing['routes'] is Map
        ? object(routing['routes'])
        : <String, dynamic>{};
    final fallbackToLocal = routing['fallbackToLocal'] != false;
    final localAgentWebLookup = routing['localAgentWebLookup'] == true;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _header(context, t('llm.routing.title'), widget.onBack),
        const SizedBox(height: 14),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 780),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _card(
                context,
                Column(
                  children: ListTile.divideTiles(
                    color: palette.border,
                    tiles: taskRouteMetaList.map((meta) {
                      final entry = routes[meta.key] is Map
                          ? object(routes[meta.key])
                          : <String, dynamic>{
                              'kind': 'local',
                              'localMode': meta.localMode,
                            };
                      final isRemote = entry['kind'] == 'remote';
                      final profileId = entry['profileId'] as String? ?? '';
                      final hasProfile = enabledProfiles.any(
                        (p) => p['id'] == profileId,
                      );
                      final sourceValue = isRemote && hasProfile
                          ? 'remote:$profileId'
                          : 'local';
                      final reasoningValue =
                          (entry['reasoningControl'] as String?) ?? 'inherit';

                      final sourceDropdown = _dropdownBox<String>(
                        context,
                        value: sourceValue,
                        items: [
                          DropdownMenuItem(
                            value: 'local',
                            child: Text(t(meta.localLabelKey)),
                          ),
                          for (final prof in enabledProfiles)
                            DropdownMenuItem(
                              value: 'remote:${prof['id']}',
                              child: Text(prof['name'] as String? ?? ''),
                            ),
                        ],
                        onChanged: (next) {
                          if (next == null) return;
                          final updatedRoutes = Map<String, dynamic>.from(
                            routes,
                          );
                          if (next == 'local') {
                            updatedRoutes[meta.key] = {
                              'kind': 'local',
                              'localMode': meta.localMode,
                            };
                          } else if (next.startsWith('remote:')) {
                            final pid = next.substring('remote:'.length);
                            final prof = profiles
                                .where((p) => p['id'] == pid)
                                .firstOrNull;
                            final defModel =
                                prof?['defaultModel'] as String? ?? '';
                            updatedRoutes[meta.key] = {
                              'kind': 'remote',
                              'profileId': pid,
                              if (defModel.isNotEmpty) 'model': defModel,
                            };
                          }
                          unawaited(
                            _persistRouting({
                              'fallbackToLocal': fallbackToLocal,
                              'localAgentWebLookup': localAgentWebLookup,
                              'routes': updatedRoutes,
                            }),
                          );
                        },
                      );

                      final modelInput = TextField(
                        controller: routeModelCtrls[meta.key],
                        decoration: InputDecoration(
                          isDense: true,
                          contentPadding: const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 11,
                          ),
                          hintText: t('llm.routing.model_override'),
                        ),
                        onSubmitted: (val) =>
                            _commitRouteModel(meta.key, routes, fallbackToLocal, val),
                        onEditingComplete: () => _commitRouteModel(
                          meta.key,
                          routes,
                          fallbackToLocal,
                          routeModelCtrls[meta.key]!.text,
                        ),
                      );

                      final reasoningDropdown = _dropdownBox<String>(
                        context,
                        value: reasoningValue,
                        items: [
                          DropdownMenuItem(
                            value: 'inherit',
                            child: Text(t('llm.profile.reasoning.inherit')),
                          ),
                          for (final lvl in reasoningLevels)
                            DropdownMenuItem(
                              value: lvl,
                              child: Text(t('llm.profile.reasoning.$lvl')),
                            ),
                        ],
                        onChanged: (next) {
                          if (next == null || !isRemote) return;
                          final updatedRoutes = Map<String, dynamic>.from(
                            routes,
                          );
                          final nextEntry = <String, dynamic>{
                            'kind': 'remote',
                            'profileId': profileId,
                            if ((entry['model'] as String?)?.isNotEmpty == true)
                              'model': entry['model'],
                            if (next != 'inherit') 'reasoningControl': next,
                          };
                          updatedRoutes[meta.key] = nextEntry;
                          unawaited(
                            _persistRouting({
                              'fallbackToLocal': fallbackToLocal,
                              'localAgentWebLookup': localAgentWebLookup,
                              'routes': updatedRoutes,
                            }),
                          );
                        },
                      );

                      return Padding(
                        padding: const EdgeInsets.symmetric(vertical: 10),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              t(meta.labelKey),
                              style: TextStyle(
                                fontWeight: FontWeight.w600,
                                fontSize: 14,
                                color: palette.ink,
                              ),
                            ),
                            const SizedBox(height: 8),
                            if (widget.compact) ...[
                              sourceDropdown,
                              if (isRemote) ...[
                                const SizedBox(height: 8),
                                Row(
                                  children: [
                                    Expanded(flex: 3, child: modelInput),
                                    const SizedBox(width: 8),
                                    Expanded(flex: 2, child: reasoningDropdown),
                                  ],
                                ),
                              ],
                            ] else
                              Row(
                                children: [
                                  Expanded(flex: 3, child: sourceDropdown),
                                  if (isRemote) ...[
                                    const SizedBox(width: 8),
                                    Expanded(flex: 3, child: modelInput),
                                    const SizedBox(width: 8),
                                    Expanded(flex: 2, child: reasoningDropdown),
                                  ],
                                ],
                              ),
                          ],
                        ),
                      );
                    }),
                  ).toList(),
                ),
                padding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 6,
                ),
              ),
              const SizedBox(height: 14),
              _card(
                context,
                Column(
                  children: ListTile.divideTiles(
                    color: palette.border,
                    tiles: [
                      SwitchListTile(
                        contentPadding: const EdgeInsets.symmetric(
                          horizontal: 4,
                        ),
                        title: Text(
                          t('llm.routing.fallback_local'),
                          style: TextStyle(color: palette.ink, fontSize: 14),
                        ),
                        value: fallbackToLocal,
                        onChanged: (next) {
                          unawaited(
                            _persistRouting({
                              'fallbackToLocal': next,
                              'localAgentWebLookup': localAgentWebLookup,
                              'routes': routes,
                            }),
                          );
                        },
                      ),
                      SwitchListTile(
                        contentPadding: const EdgeInsets.symmetric(
                          horizontal: 4,
                        ),
                        title: Text(
                          t('llm.local_agent.web_lookup'),
                          style: TextStyle(color: palette.ink, fontSize: 14),
                        ),
                        value: localAgentWebLookup,
                        onChanged: (next) {
                          unawaited(
                            _persistRouting({
                              'fallbackToLocal': fallbackToLocal,
                              'localAgentWebLookup': next,
                              'routes': routes,
                            }),
                          );
                        },
                      ),
                      ListTile(
                        contentPadding: const EdgeInsets.symmetric(
                          horizontal: 4,
                        ),
                        title: Text(
                          t('llm.routing.manage_profiles'),
                          style: TextStyle(
                            color: palette.accent,
                            fontWeight: FontWeight.w600,
                            fontSize: 14,
                          ),
                        ),
                        trailing: const Icon(Icons.chevron_right, size: 18),
                        onTap: () => widget.onNavigate('api-profiles'),
                      ),
                    ],
                  ).toList(),
                ),
                padding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 4,
                ),
              ),
              if (statusMessage.isNotEmpty) ...[
                const SizedBox(height: 10),
                Text(
                  statusMessage,
                  style: TextStyle(
                    fontSize: 13,
                    color: statusError ? palette.error : palette.success,
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }

  void _commitRouteModel(
    String taskKey,
    Json routes,
    bool fallbackToLocal,
    String rawValue,
  ) {
    final prev = routes[taskKey];
    if (prev is! Map || prev['kind'] != 'remote') return;
    final val = rawValue.trim();
    final updatedRoutes = Map<String, dynamic>.from(routes);
    updatedRoutes[taskKey] = {
      'kind': 'remote',
      'profileId': prev['profileId'],
      if (val.isNotEmpty) 'model': val,
      if (prev['reasoningControl'] != null)
        'reasoningControl': prev['reasoningControl'],
    };
    unawaited(
      _persistRouting({
        'fallbackToLocal': fallbackToLocal,
        'localAgentWebLookup': routing['localAgentWebLookup'] == true,
        'routes': updatedRoutes,
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (loading && profiles.isEmpty) {
      return const Padding(
        padding: EdgeInsets.all(24),
        child: Center(child: CircularProgressIndicator()),
      );
    }
    if (widget.screen == 'api-profile-editor') return _buildEditor(context);
    if (widget.screen == 'model-routing') return _buildRouting(context);
    return _buildProfiles(context);
  }
}
