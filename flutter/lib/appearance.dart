// The pinned Flutter SDK still ships the Material widgets.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

const readingDetailWidth = 690.0;

class StudyPalette {
  const StudyPalette({
    required this.brightness,
    required this.background,
    required this.panel,
    required this.paper,
    required this.raised,
    required this.ink,
    required this.quiet,
    required this.ghost,
    required this.border,
    required this.accent,
    required this.action,
    required this.tint,
    required this.error,
    required this.errorAction,
    required this.errorSubtle,
    required this.rejected,
    required this.success,
    required this.scrim,
  });

  static const onAction = Colors.white;

  final Brightness brightness;
  final Color background;
  final Color panel;
  final Color paper;
  final Color raised;
  final Color ink;
  final Color quiet;
  final Color ghost;
  final Color border;
  final Color accent;
  final Color action;
  final Color tint;
  final Color error;
  final Color errorAction;
  final Color errorSubtle;
  final Color rejected;
  final Color success;
  final Color scrim;

  static const light = StudyPalette(
    brightness: Brightness.light,
    background: Color(0xfff5f4f9),
    panel: Color(0xffffffff),
    paper: Color(0xfffcfaf7),
    raised: Color(0xfff8f7fc),
    ink: Color(0xff24243a),
    quiet: Color(0xff53546e),
    ghost: Color(0xff8e8da2),
    border: Color(0xffe2dfeb),
    accent: Color(0xff5141b8),
    action: Color(0xff5141b8),
    tint: Color(0xffeeebfc),
    error: Color(0xff962e38),
    errorAction: Color(0xff962e38),
    errorSubtle: Color(0xffffeef1),
    rejected: Color(0xfff8d9dd),
    success: Color(0xff21674e),
    scrim: Color(0x4725243a),
  );

  static const dark = StudyPalette(
    brightness: Brightness.dark,
    background: Color(0xff171622),
    panel: Color(0xff211f2d),
    paper: Color(0xff25222c),
    raised: Color(0xff2a2636),
    ink: Color(0xffede9f6),
    quiet: Color(0xffc2bcd1),
    ghost: Color(0xffa09ab0),
    border: Color(0xff49435b),
    accent: Color(0xffbfb3ff),
    action: Color(0xff6651c2),
    tint: Color(0xff372e52),
    error: Color(0xfff4aeb7),
    errorAction: Color(0xff963b4e),
    errorSubtle: Color(0xff432834),
    rejected: Color(0xff502b3f),
    success: Color(0xff8dd6b7),
    scrim: Color(0x94000000),
  );

  static StudyPalette forBrightness(Brightness brightness) =>
      brightness == Brightness.dark ? dark : light;

  static StudyPalette of(BuildContext context) =>
      forBrightness(Theme.of(context).brightness);

  static final lightTheme = _theme(light);
  static final darkTheme = _theme(dark);

  static ThemeData _theme(StudyPalette palette) {
    const fontFallback = ['TypologueCJK', 'TypologueIPA'];
    final isDark = palette.brightness == Brightness.dark;
    final scheme = ColorScheme.fromSeed(
      seedColor: light.accent,
      brightness: palette.brightness,
    );
    final base = isDark ? ThemeData.dark() : ThemeData.light();
    final inputBorder = OutlineInputBorder(
      borderRadius: BorderRadius.circular(9),
      borderSide: BorderSide(color: palette.border),
    );
    return ThemeData(
      useMaterial3: true,
      colorScheme: isDark
          ? scheme.copyWith(
              primary: palette.accent,
              primaryContainer: palette.tint,
              onPrimaryContainer: palette.ink,
              surface: palette.panel,
              onSurface: palette.ink,
              onSurfaceVariant: palette.quiet,
              surfaceContainer: palette.raised,
              surfaceContainerHigh: palette.raised,
              outline: palette.border,
              outlineVariant: palette.border,
              error: palette.error,
              scrim: Colors.black,
            )
          : scheme.copyWith(
              outline: palette.border,
              outlineVariant: palette.border,
            ),
      scaffoldBackgroundColor: palette.background,
      cardTheme: isDark ? CardThemeData(color: palette.panel) : null,
      inputDecorationTheme: InputDecorationTheme(
        filled: true,
        fillColor: palette.panel,
        border: inputBorder,
        enabledBorder: inputBorder,
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(9),
          borderSide: BorderSide(color: palette.accent, width: 1.5),
        ),
      ),
      outlinedButtonTheme: OutlinedButtonThemeData(
        style: OutlinedButton.styleFrom(
          foregroundColor: palette.ink,
          backgroundColor: palette.panel,
          side: BorderSide(color: palette.border),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
        ),
      ),
      switchTheme: SwitchThemeData(
        thumbColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return onAction;
          return isDark ? palette.ink : palette.panel;
        }),
        trackColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return palette.action;
          return isDark ? palette.raised : palette.ghost;
        }),
        trackOutlineColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return Colors.transparent;
          return isDark ? palette.border : palette.ghost;
        }),
      ),
      filledButtonTheme: isDark
          ? FilledButtonThemeData(
              style: FilledButton.styleFrom(
                backgroundColor: palette.action,
                foregroundColor: onAction,
              ),
            )
          : null,
      fontFamily: 'TypologueCJK',
      fontFamilyFallback: fontFallback,
      textTheme: base.textTheme.apply(
        fontFamily: 'TypologueCJK',
        fontFamilyFallback: fontFallback,
        bodyColor: palette.ink,
        displayColor: palette.ink,
      ),
    );
  }
}
