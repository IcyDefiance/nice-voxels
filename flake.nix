{
  description = "Dev shell for nice-voxels";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      # Bevy loads these by name when the game starts, so the game must find
      # them at run time too, not only when it's built.
      runtimeLibs = with pkgs; [
        alsa-lib
        udev
        vulkan-loader
        wayland
        libxkbcommon
        libx11
        libxcursor
        libxi
        libxrandr
      ];
    in
    {
      # Rust itself comes from rustup, outside this shell.
      devShells.${system}.default = pkgs.mkShell {
        nativeBuildInputs = [
          pkgs.pkg-config
          # GitHub CLI, for working with the repo's issues, PRs and releases.
          pkgs.gh
        ];
        buildInputs = runtimeLibs;
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
      };
    };
}
