# Minimal NixOS configuration for the Amlogic S7D (S905X5M, Mali-G310, 2 GB RAM) box.
{ lib
, lumonServer
, lumonShell
, lumonUi
, amlogicOptee ? null
, ...
}:

{
  imports = [
    ./module.nix
  ];

  nixpkgs.hostPlatform = lib.mkDefault "aarch64-linux";

  services.lumon = {
    enable = true;
    serverPackage = lumonServer;
    shellPackage = lumonShell;
    uiPackage = lumonUi;
    opteePackage = amlogicOptee;
  };
}
