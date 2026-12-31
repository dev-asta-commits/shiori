{
  description = "Loom — a terminal reader for Obsidian vaults";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-26.05";

  outputs = { self, nixpkgs }:
    let
      eachSystem = nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ];
    in {
      packages = eachSystem (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        in rec {
          default = loom;
          loom = pkgs.rustPlatform.buildRustPackage {
            pname = "loom";
            inherit (manifest.package) version;
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                ./Cargo.toml ./Cargo.lock ./src ./tests ./examples
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            nativeCheckInputs = [ pkgs.python3 ];
            preCheck = "export HOME=$TMPDIR";
            meta = {
              inherit (manifest.package) description;
              mainProgram = "loom";
              platforms = [ "x86_64-linux" "aarch64-linux" ];
            };
          };
        });
    };
}
