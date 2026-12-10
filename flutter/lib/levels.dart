import 'dart:convert';

import 'bridge.dart';

const levelSchemes = ['curriculum', 'exam'];

List<Json> levelAssignments(Json item) =>
    objects(item['levelAssignments'] ?? const []);

String levelKey(Json level) => jsonEncode([
  level['source'],
  level['revision'],
  level['levelId'],
  level['status'],
]);

Json levelQuery(Json level) => {
  'source': level['source'],
  'revision': level['revision'],
  'levelId': level['levelId'],
  'status': level['status'],
};

String levelLabel(
  Json level,
  String locale,
  String Function(String) translate,
) {
  final names = object(level['label']);
  final name = (names[locale] ?? names['en']) as String;
  final status = level['status'];
  return status == 'mapped'
      ? name
      : '$name · ${translate('review.classification.$status')}';
}

String levelCitation(
  Json level,
  String locale,
  String Function(String) translate,
) {
  final unit = level['unit'] as Map?;
  return [
    levelLabel(level, locale, translate),
    level['sourceName'],
    level['edition'],
    unit?[locale] ?? unit?['en'],
    level['locator'],
  ].whereType<String>().join(' · ');
}
