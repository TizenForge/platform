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
          id = "pip";
          name = "PIP";
          privileges = [ "window.priority.set" ];
          extraFiles = [
            {
              source = ../checks/streams/640x360.h264;
              target = "res/app/640x360.h264";
            }
          ];
          inherit prefix;
        };
    in
    {
      lib.package = package;
      packages.x86_64-linux.default = package { prefix = "org.example"; };
    };
}
