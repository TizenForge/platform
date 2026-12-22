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
          id = "slint";
          name = "Slint";
          icon = ./icon.png;
          inherit prefix;
        };
      app = package { prefix = "org.example"; };
    in
    {
      lib.package = package;
      packages.x86_64-linux = {
        default = app;
        inherit (app) debug;
      };
      checks.x86_64-linux = app.checks;
      apps.x86_64-linux = app.apps;
      devShells.x86_64-linux.default = loader.devShells.x86_64-linux.default;
    };
}
