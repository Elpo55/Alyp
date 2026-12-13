set -eu
jobs=$1
case "$(uname -s)" in
  MSYS*|MINGW*) set -- --target-os=mingw32 --extra-ldflags=-static-libgcc ;;
  Darwin) set -- --install-name-dir=@loader_path ;;
  *) set -- ;;
esac
./configure --prefix=../out "$@" \
  --disable-static --enable-shared --disable-autodetect \
  --disable-doc --disable-programs --disable-debug --disable-network \
  --disable-avdevice --disable-avfilter --disable-swresample \
  --disable-everything --enable-protocol=file \
  --enable-demuxer=mov,matroska,avi,asf,flv,h264,hevc,mpegts,mpegvideo,mpegps,ivf,ogg,rawvideo,yuv4mpegpipe,gif \
  --enable-parser=h264,hevc,vp8,vp9,av1,mpegvideo,mpeg4video,mjpeg \
  --enable-decoder=h264,hevc,vp8,vp9,av1,mpeg4,msmpeg4v2,msmpeg4v3,mjpeg,mpeg1video,mpeg2video,rawvideo,prores,theora,wmv2,wmv3,gif,webp \
  --enable-muxer=mp4,mov,matroska,avi --enable-encoder=mpeg4
make -j"$jobs"
make install
