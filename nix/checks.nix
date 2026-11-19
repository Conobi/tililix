# `nix flake check` targets. The VM checks need /dev/kvm; use the
# `smoke-vm` app (or build them explicitly) on machines without it.
{ pkgs, tililix }:
let
  vm = import ./smoke-vm.nix { inherit pkgs tililix; };
in
{
  smoke-x11 = vm.mkTest "x11";
  smoke-wayland = vm.mkTest "wayland";
}
