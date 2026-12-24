{
  description = "Push your laptop's pointer through the screen edge onto your Android phone";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = nixpkgs.lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
      ];
    in
    {
      packages = systems (system: {
        default = nixpkgs.legacyPackages.${system}.callPackage ./package.nix { };
      });

      nixosModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.gecis;
        in
        {
          options.programs.gecis = {
            enable = lib.mkEnableOption "gecis";
            users = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
              description = ''
                Users to add to the `input` group, so gecis runs without sudo. Every program they run can then read
                the keyboard.
              '';
            };
          };
          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ (pkgs.callPackage ./package.nix { }) ];
            users.groups.input.members = cfg.users;
          };
        };
    };
}
