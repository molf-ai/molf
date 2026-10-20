# The core is reached through JNA, which finds classes, fields and callbacks by
# reflection: the UniFFI bindings (molf.core) register their native methods
# with Native.register and read Structure fields by name, so R8 must keep
# their names as written.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class molf.core.** { *; }
# JNA's desktop-only paths name AWT, which Android does not have.
-dontwarn java.awt.**
