# The mobile host is loaded by class name and its commands are called by reflection.
-keepattributes *Annotation*
-keep class org.typologue.desktop.MobileHost { *; }
-keepclassmembers class org.typologue.desktop.MainActivity {
    native void nativeInferenceLifecycle(int);
}
