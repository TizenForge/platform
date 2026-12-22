{
  inputs = {
    loader.url = "git+https://github.com/TizenForge/loader.git";
    platform = {
      url = "git+https://github.com/TizenForge/platform.git";
      inputs.loader.follows = "loader";
    };
  };

  outputs =
    {
      self,
      loader,
      platform,
    }:
    let
      package =
        { prefix }:
        loader.lib.nativeApp {
          crate = ./.;
          inherit platform;
          id = "peer";
          name = "Peer";
          service = true;
          privileges = [ "mediacontroller.server" ];
          inherit prefix;
        };
    in
    {
      lib.package = package;
      packages.x86_64-linux.default = package { prefix = "org.example"; };
    };
}
