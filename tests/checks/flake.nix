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
        {
          prefix,
          context ? "owner",
        }:
        loader.lib.nativeApp {
          crate = ./.;
          inherit platform;
          id = if context == "owner" then "checks" else "checks-${context}";
          name = "Checks";
          inherit context;
          icon = ./icon.png;
          privileges = [
            "alarm.get"
            "alarm.set"
            "appdir.shareddata"
            "appmanager.kill.bgapp"
            "appmanager.launch"
            "application.info"
            "display"
            "internet"
            "mediacontroller.client"
            "mediacontroller.server"
            "mediastorage"
            "network.get"
            "notification"
            "packagemanager.clearcache"
            "packagemanager.info"
            "recorder"
            "volume.set"
          ];
          extraFiles = [
            {
              source = ./test.mp4;
              target = "res/app/test.mp4";
            }
          ]
          ++ map (name: {
            source = ./streams + "/${name}";
            target = "res/app/streams/${name}";
          }) [ "hdr10.hevc" "hdr10plus.hevc" "hdr10plus.t35" "hlg.hevc" "hdr-vp9.ivf" "hdr-av1.ivf" "640x360.h264" "1280x720.h264" "tone.aac" "tone6.aac" "tone.ac3" "tone.eac3" "silence.ac3" "silence.eac3" "tone.flac" "tone.alac" "tone.vorbis" "tone2.opus" "tone6.opus" "tone.dts" "tone.thd" "tracks.mp4" "tracks.srt" "main.m3u8" "low.m3u8" "low0.ts" "low1.ts" "low2.ts" "low3.ts" "low4.ts" "low5.ts" "low6.ts" "low7.ts" "high.m3u8" "high0.ts" "high1.ts" "high2.ts" "high3.ts" "high4.ts" "high5.ts" "high6.ts" "high7.ts" ]
          ++ map (name: {
            source = ./images + "/${name}.jpg";
            target = "res/app/images/${name}.jpg";
          }) [ "420" "422" "444" "gray" "even-420" "even-422" "even-444" "even-gray" "big-420" ]
          ++ map (name: {
            source = ../../crates/tizenforge-image/tests/images + "/${name}";
            target = "res/app/formats/${name}";
          }) (builtins.filter (name: builtins.match ".*[.]py" name == null) (builtins.attrNames (builtins.readDir ../../crates/tizenforge-image/tests/images)));
          inherit prefix;
        };
    in
    {
      lib.package = package;
      packages.x86_64-linux.default = package { prefix = "org.example"; };
    };
}
