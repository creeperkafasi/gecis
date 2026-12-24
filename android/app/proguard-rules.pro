# Clip runs from the APK under app_process (see Clip.kt): nothing in the app calls it
-keep class dev.denizt.gecis.Clip { public static void main(java.lang.String[]); }
