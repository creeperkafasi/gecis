{
  lib,
  rustPlatform,
  makeWrapper,
  android-tools, # adb: everything to do with the phone
  wl-clipboard, # the shared clipboard
  file, # MIME types of copied files
  curl, # --install-apk
}:

rustPlatform.buildRustPackage {
  pname = "gecis";
  version = (lib.importTOML ./Cargo.toml).package.version;
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./src
    ];
  };
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ makeWrapper ];
  postInstall = ''
    wrapProgram $out/bin/gecis --prefix PATH : ${
      lib.makeBinPath [
        android-tools
        wl-clipboard
        file
        curl
      ]
    }
  '';

  meta = {
    description = "Push your laptop's pointer through the screen edge onto your Android phone";
    homepage = "https://github.com/creeperkafasi/gecis";
    license = lib.licenses.gpl3Only;
    mainProgram = "gecis";
    platforms = lib.platforms.linux;
  };
}
