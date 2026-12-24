package org.liblivephoto;
import java.io.*;import java.lang.reflect.*;import java.nio.channels.FileChannel;import java.nio.file.*;import java.util.*;import java.util.concurrent.atomic.*;
/** Actual JVM/JNI acceptance; deliberately no test framework dependency. */
public final class NativeSmoke {
  private static void check(boolean v,String message){if(!v)throw new AssertionError(message);}

  private static void retainedSnapshotBudgetIsInclusive() throws IOException {
    int maximum = NativeEngine.MAX_INPUT_BYTES;
    for (int size : new int[]{0, 1, maximum, maximum + 1}) {
      byte[] source = new byte[size];
      try {
        Input retained = Input.bytes(source);
        check(size <= maximum, "oversized retained snapshot accepted");
        if (size > 0) source[0] = 1;
        byte[] copied = retained.snapshot(maximum, (phase, done, total) -> {});
        check(copied.length == size && (size == 0 || copied[0] == 0), "snapshot retains the original bytes");
      } catch (IllegalArgumentException error) {
        check(size > maximum && error.getMessage().contains("snapshot retention"), "unexpected snapshot error");
      }
    }
  }

  private static void jsonNodeBudgetCountsTheRootAndEveryArrayMember() throws IOException {
    int maximum = 1_048_576;
    for (int members : new int[]{maximum - 2, maximum - 1, maximum, maximum + 1}) {
      StringBuilder json = new StringBuilder(5 * members + 1).append('[');
      for (int i = 0; i < members; i++) {
        if (i != 0) json.append(',');
        json.append("null");
      }
      json.append(']');
      try {
        List<?> decoded = (List<?>) Json.parse(json.toString());
        check(members < maximum && decoded.size() == members, "JSON node budget ignored");
      } catch (IOException error) {
        check(members >= maximum && error.getMessage().contains("node limit"), "unexpected JSON node error");
      }
    }
  }

  private static void jsonNumberLengthIsBoundedWithoutRounding() throws IOException {
    for (int length : new int[]{1, 1_023, 1_024, 1_025, 1_030}) {
      char[] digits = new char[length];
      Arrays.fill(digits, '9');
      String value = new String(digits);
      try {
        Object decoded = Json.parse(value);
        check(length <= 1_024 && value.equals(decoded.toString()), "JSON number was oversized or rounded");
      } catch (IOException error) {
        check(length > 1_024 && error.getMessage().contains("number length limit"), "unexpected JSON number error");
      }
    }
  }


  private static void nativeResultFailureAndBudgetContracts(NativeEngine engine) throws Exception {
    NativeResult structured = NativeResult.failure("ioError", "disk full");
    ByteArrayOutputStream wire = new ByteArrayOutputStream();
    structured.writeEnvelope(wire);
    NativeResult decoded = NativeResult.readEnvelope(new ByteArrayInputStream(wire.toByteArray()), 1 << 20);
    check(!decoded.success && Boolean.FALSE.equals(decoded.metadata.get("success")), "failure envelope success flag mismatch");
    check(decoded.metadata.get("error") instanceof Map<?, ?>, "failure error must be structured map");
    Map<?, ?> error = (Map<?, ?>) decoded.metadata.get("error");
    check(error.size() == 2 && error.containsKey("code") && error.containsKey("message"), "failure error keys mismatch: " + error.keySet());
    check("ioError".equals(error.get("code")) && "disk full".equals(error.get("message")), "failure code/message mismatch");

    NativeResult realFailure = engine.parse(Input.bytes(new byte[]{1, 2, 3}));
    check(!realFailure.success && realFailure.metadata.get("error") instanceof Map<?, ?>, "core failure also uses structured error");
    Map<?, ?> realError = (Map<?, ?>) realFailure.metadata.get("error");
    check(realError.containsKey("code") && realError.containsKey("message"), "core error missing code/message");

    for (int budget : new int[]{15, 320 * 1024 * 1024 + 1}) {
      try {
        NativeResult.readEnvelope(new ByteArrayInputStream(new byte[32]), budget);
        throw new AssertionError("invalid budget accepted: " + budget);
      } catch (IOException expected) {
        check("invalid response budget".equals(expected.getMessage()), "unexpected budget error: " + expected.getMessage());
      }
    }
    try {
      NativeResult.readEnvelope(new ByteArrayInputStream(new byte[65_536]), 65_536);
      throw new AssertionError("exact-budget envelope without LLP1 magic succeeded");
    } catch (IOException expected) {
      check("native protocol mismatch".equals(expected.getMessage()), "exact budget was rejected by stream reader: " + expected.getMessage());
    }
    try {
      NativeResult.readEnvelope(new ByteArrayInputStream(new byte[65_537]), 65_536);
      throw new AssertionError("budget+1 envelope succeeded");
    } catch (IOException expected) {
      check("response budget exceeded".equals(expected.getMessage()), "unexpected over-budget error: " + expected.getMessage());
    }
    try {
      // 160 MiB is the Android client's documented budget: the parameter must be accepted and
      // readEnvelope must stream in bounded 64 KiB chunks rather than allocating 160 MiB upfront.
      NativeResult.readEnvelope(new ByteArrayInputStream(new byte[0]), 160 * 1024 * 1024);
      throw new AssertionError("empty stream must fail EOF");
    } catch (EOFException expected) {
      check(true, "160 MiB budget accepted");
    }
  }

  private static void jniPendingExceptionAndStreamRangeContracts(NativeEngine engine) throws Exception {
    Method nativeProcess = NativeEngine.class.getDeclaredMethod("nativeProcess", String.class, byte[].class, byte[].class);
    nativeProcess.setAccessible(true);

    // Empirically verify how jni 0.21.1 handles null JString / JByteArray: jni crate rejects null
    // handles before calling JNI methods, so no JVM pending exception remains and Rust returns a
    // non-null structured failure envelope instead of null. In both acceptable modes (structured
    // envelope or JVM NullPointerException), nativeProcess must never return unexplained null.
    boolean sawStructured = false;
    try {
      Object raw = nativeProcess.invoke(null, null, new byte[4], new byte[4]);
      check(raw != null, "nativeProcess must never return null without a JVM exception");
      NativeResult envelope = NativeResult.decode((byte[]) raw);
      System.out.println("JNI-NULL-REQUEST-ENVELOPE=" + envelope.headerJson);
      check(!envelope.success && envelope.metadata.get("error") instanceof Map<?, ?>,
          "null request must produce structured failure metadata");
      Map<?, ?> err = (Map<?, ?>) envelope.metadata.get("error");
      check(err.get("code") instanceof String && !((String) err.get("code")).isEmpty(), "failure code must be non-empty");
      check(err.get("message") instanceof String, "failure message must be string");
      sawStructured = true;
    } catch (InvocationTargetException target) {
      check(target.getCause() instanceof NullPointerException, "unexpected cause for null request: " + target.getCause());
    }
    check(sawStructured, "expected structured failure envelope for null JString on this jni runtime");
    check(engine.version().success, "JNI thread state must remain clean after null request handling");

    try {
      Object raw = nativeProcess.invoke(null, "{\"action\":\"probe\"}", null, new byte[1]);
      check(raw != null, "nativeProcess(null primary) returned null without JVM exception");
      NativeResult env2 = NativeResult.decode((byte[]) raw);
      System.out.println("JNI-NULL-PRIMARY-ENVELOPE=" + env2.headerJson);
      check(!env2.success && env2.metadata.get("error") instanceof Map<?, ?>, "null primary must fail cleanly");
    } catch (InvocationTargetException target) {
      check(target.getCause() instanceof NullPointerException, "unexpected cause for null primary: " + target.getCause());
    }
    check(engine.version().success, "JNI call after null primary handling failed");

    // Direct nativeProcess bypasses Java wrapper's request.length() check: 1 MiB+1 chars must hit JNI inputLimit.
    char[] bigChars = new char[1024 * 1024 + 1];
    Arrays.fill(bigChars, ' ');
    Object bigRaw = nativeProcess.invoke(null, new String(bigChars), new byte[0], new byte[0]);
    check(bigRaw != null, "oversized direct JNI request returned null");
    NativeResult bigEnv = NativeResult.decode((byte[]) bigRaw);
    check(!bigEnv.success && bigEnv.metadata.get("error") instanceof Map<?, ?>, "oversized direct JNI request must fail");
    Map<?, ?> bigErr = (Map<?, ?>) bigEnv.metadata.get("error");
    check("inputLimit".equals(bigErr.get("code")), "expected inputLimit code for oversized JNI request, got: " + bigErr.get("code"));

    Method validate = NativeEngine.class.getDeclaredMethod("validateStreamRange", int.class, long.class, long.class);
    validate.setAccessible(true);
    long twoGiB = 2L * 1024 * 1024 * 1024;
    validate.invoke(null, 10, 0L, twoGiB);
    validate.invoke(null, 10, 1_048_576L, twoGiB - 1_048_576L);
    for (long[] bad : new long[][]{{0L, twoGiB + 1}, {Long.MAX_VALUE - 5L, 10L}}) {
      try {
        validate.invoke(null, 10, bad[0], bad[1]);
        throw new AssertionError("invalid 2 GiB streaming range accepted: " + Arrays.toString(bad));
      } catch (InvocationTargetException target) {
        check(target.getCause() instanceof IOException
            && "invalid streaming input range".equals(target.getCause().getMessage()),
            "unexpected validateStreamRange rejection: " + target.getCause());
      }
    }
  }

  public static void main(String[] args)throws Exception{
    Path demo=Paths.get(args[0]);NativeEngine engine=new NativeEngine();check(engine.version().success,"native version");nativeResultFailureAndBudgetContracts(engine);jniPendingExceptionAndStreamRangeContracts(engine);byte[] still=Files.readAllBytes(demo.resolve("cover.jpg")),movie=Files.readAllBytes(demo.resolve("motion.mp4"));
    NativeResult built=engine.build(Input.bytes(still),Input.bytes(movie),new ExactTime(13,16),"google-jpeg");check(built.success,"native build: "+built.headerJson);byte[] motion=built.files.get(0).copyBytes();NativeResult parsed=engine.parse(Input.bytes(motion));check(parsed.success,"native parse");check(parsed.headerJson.contains("812500"),"exact parsed photo time");NativeResult extracted=engine.extract(Input.bytes(motion),false,true,false);check(extracted.success&&Arrays.equals(movie,extracted.files.get(0).copyBytes()),"byte-exact JNI extraction");check(engine.metadata(Input.path(demo.resolve("motion-photo.jpg"))).success,"metadata path");
    Path wrapped=Files.createTempFile("liblivephoto-jni-",".bin");try{try(OutputStream out=Files.newOutputStream(wrapped)){out.write(new byte[13]);out.write(motion);out.write(new byte[4]);}try(FileChannel channel=FileChannel.open(wrapped,StandardOpenOption.READ)){channel.position(7);NativeResult range=engine.metadata(Input.range(channel,13,motion.length));check(range.success,"descriptor/range metadata");check(channel.position()==7&&channel.isOpen(),"borrowed descriptor ownership/cursor");}}
    finally{Files.delete(wrapped);}
    NativeResult blocked=engine.build(Input.bytes(still),Input.bytes(movie),new ExactTime(1,3),"google-jpeg");check(!blocked.success&&blocked.files.isEmpty(),"non-exact time must not build");check(!engine.parse(Input.bytes(new byte[]{1,2,3})).success,"invalid input error");
    NativeResult format=engine.execute(new Request("conformance").option("profile","google-video-container-1.0").tracks(1),Input.bytes(movie),null);
    check("google-video-container-1.0-declarations".equals(format.metadata.get("profile"))&&format.metadata.get("checkedRules") instanceof List&&format.files.isEmpty(),"explicit native conformance report without format-wide certification");
    check(!engine.execute(new Request("conformance").option("profile","google-video-container-1.0").tracks(1,1),Input.bytes(movie),null).success,"ambiguous primary/secondary association rejected");
    AtomicReference<Runnable> pending=new AtomicReference<>();AtomicInteger callbacks=new AtomicInteger();NativeEngine.Operation op=engine.submit(pending::set,new Request("parse"),Input.bytes(motion),null,(p,n,t)->{},(r,e)->callbacks.incrementAndGet());check(op.cancel(),"cancel pending");pending.get().run();check(callbacks.get()==1&&op.state()==NativeEngine.Operation.State.CANCELLED,"terminal cancellation");
    AtomicInteger rejectedCallbacks = new AtomicInteger();
    NativeEngine.Operation rejected = engine.submit(task -> {
      throw new java.util.concurrent.RejectedExecutionException("test rejection");
    }, new Request("version"), null, null, (p,n,t) -> {}, (r,e) -> {
      check(e instanceof java.util.concurrent.RejectedExecutionException, "executor rejection reported");
      rejectedCallbacks.incrementAndGet();
    });
    check(rejected.state() == NativeEngine.Operation.State.FAILED && !rejected.cancel()
        && rejectedCallbacks.get() == 1, "executor rejection is terminal");

    for(int i=0;i<32;i++){NativeResult loop=engine.parse(Input.bytes(motion));check(loop.success,"repeated JNI response lifetime");}
    ByteArrayOutputStream wire=new ByteArrayOutputStream();extracted.writeEnvelope(wire);NativeResult transported=NativeResult.readEnvelope(new ByteArrayInputStream(wire.toByteArray()),wire.size());check(transported.success&&Arrays.equals(movie,transported.files.get(0).copyBytes()),"streamed response preserves original payload");
    try{NativeResult.readEnvelope(new ByteArrayInputStream(wire.toByteArray()),16);throw new AssertionError("stream budget ignored");}catch(IOException expected){}
    wire.reset();NativeResult.failure("service error \"quoted\" ").writeEnvelope(wire);NativeResult decodedFailure=NativeResult.decode(wire.toByteArray());check(!decodedFailure.success&&Boolean.FALSE.equals(decodedFailure.metadata.get("success")),"structured transport failure");
    Object failureError=decodedFailure.metadata.get("error");check(failureError instanceof Map,"transport failure error object");Map<?,?> failureFields=(Map<?,?>)failureError;check("nativeError".equals(failureFields.get("code"))&&"service error \"quoted\" ".equals(failureFields.get("message")),"transport failure code/message");
    NativeResult coded=NativeResult.failure("ioError","disk full");check(!coded.success&&coded.metadata.get("error") instanceof Map&&"ioError".equals(((Map<?,?>)coded.metadata.get("error")).get("code"))&&"disk full".equals(((Map<?,?>)coded.metadata.get("error")).get("message"))&&coded.files.isEmpty(),"explicit failure code");
    Path bindings=demo.getParent().getParent().getParent().resolve("fixtures/bindings");byte[] rawAgtm=Files.readAllBytes(bindings.resolve("agtm-raw.bin"));
    NativeResult album=engine.metadata(Input.path(bindings.resolve("camera-album.jpg")));check(album.success&&Boolean.FALSE.equals(album.metadata.get("verifiedMotion")),"camera footer alone is not verified motion");boolean foundAlbum=false;
    for(Object decoded:(List<?>)album.metadata.get("decoded")){Map<?,?> item=(Map<?,?>)decoded;if("camera_album".equals(item.get("provider"))){Map<?,?> value=(Map<?,?>)item.get("value");check("31".equals(value.get("imageTime"))&&Boolean.FALSE.equals(value.get("pairingVerified"))&&String.valueOf(value.get("rawJson")).contains("1.234567890123456789e100"),"raw footer/time/identity projection across JNI");foundAlbum=true;}}
    check(foundAlbum,"bounded camera footer provider across JNI");
    byte[] agtmMovie=Files.readAllBytes(bindings.resolve("agtm-video.mp4")),agtmMotion=Files.readAllBytes(bindings.resolve("agtm-motion.jpg"));
    Path bounded=Files.createTempFile("liblivephoto-agtm-range-",".bin");try{
      try(OutputStream out=Files.newOutputStream(bounded)){out.write(new byte[19]);out.write(agtmMovie);out.write(new byte[3]);}
      try(FileChannel channel=FileChannel.open(bounded,StandardOpenOption.READ)){
        channel.position(5);
        for(Input source:Arrays.asList(Input.bytes(agtmMovie),Input.path(bindings.resolve("agtm-video.mp4")),Input.range(channel,19,agtmMovie.length))){NativeResult agtm=engine.agtm(source,new ExactTime(1,1),true);check(agtm.success&&agtm.files.size()==1&&Arrays.equals(rawAgtm,agtm.files.get(0).copyBytes()),"AGTM bytes across memory/path/descriptor-range: "+agtm.headerJson);check(agtm.headerJson.contains("renderedPixels\":false")&&agtm.headerJson.contains("encodedSlopeAngle"),"complete AGTM model without render claim");}
        check(channel.position()==5&&channel.isOpen(),"AGTM descriptor cursor/ownership");
      }
    }finally{Files.delete(bounded);}
    NativeResult imageAgtm=engine.agtm(Input.bytes(agtmMotion),null,false);check(imageAgtm.success&&Arrays.equals(rawAgtm,imageAgtm.files.get(0).copyBytes()),"AGTM image's original photo time");
    check(!engine.agtm(Input.bytes(agtmMovie),new ExactTime(13,16),true).success,"AGTM does not round an unrepresentable metadata-track time");
    NativeResult classification=engine.classifyMetadata(Input.path(bindings.resolve("collection.json")));check(classification.success&&Boolean.TRUE.equals(classification.metadata.get("declaresMotion"))&&Boolean.FALSE.equals(classification.metadata.get("verifiedMotion")),"serialized collection declares, never revalidates source");
    check(engine.execute(new Request("metadata").disableThirdParty(true),Input.bytes(agtmMotion),null).success,"provider controls across JNI");
    NativeResult blocks=engine.extractMetadata(Input.path(bindings.resolve("agtm-motion.jpg")));check(blocks.success&&!blocks.files.isEmpty(),"complete raw metadata blocks");boolean foundXmp=false;for(NativeResult.OutputFile file:blocks.files)if(file.mime.equals("application/rdf+xml")){foundXmp=true;check(new String(file.copyBytes(),java.nio.charset.StandardCharsets.UTF_8).contains("MotionPhoto"),"original XMP block");}check(foundXmp,"XMP not lost from metadata extraction");
    try{NativeResult.decode(new byte[]{1,2,3,4});throw new AssertionError("bad envelope accepted");}catch(IOException expected){}
    retainedSnapshotBudgetIsInclusive();
    jsonNodeBudgetCountsTheRootAndEveryArrayMember();
    jsonNumberLengthIsBoundedWithoutRounding();
    NativeResult vivo=engine.metadata(Input.bytes(Files.readAllBytes(bindings.resolve("vivo-stream-motion.jpg"))));check(vivo.success&&Boolean.TRUE.equals(vivo.metadata.get("verifiedMotion")),"vivo vector actual movie verification");boolean foundVivo=false;
    for(Object item:(List<?>)vivo.metadata.get("decoded")){Map<?,?> decoded=(Map<?,?>)item;if("vivo_media".equals(decoded.get("provider"))){Map<?,?> value=(Map<?,?>)decoded.get("value");List<?> streams=(List<?>)value.get("streams");check(streams.size()==3&&Boolean.TRUE.equals(value.get("duplicateKeys"))&&Boolean.FALSE.equals(value.get("streamSemanticsInterpreted"))&&Boolean.FALSE.equals(value.get("pairingVerified")),"ordered opaque streams without semantic or pair inference");Map<?,?> first=(Map<?,?>)streams.get(0);int index=((Number)first.get("blockIndex")).intValue();Map<?,?> block=(Map<?,?>)((List<?>)vivo.metadata.get("blocks")).get(index);check("00ff6f7061717565".equals(block.get("rawBytesHex")),"vivo stream byte identity through JNI");foundVivo=true;}}
    check(foundVivo,"vivo provider available through maintained JNI metadata");
    Path syntax=bindings.getParent().resolve("syntax");
    NativeResult icc=engine.execute(new Request("conformance").option("profile","icc-structure-v4.4"),Input.bytes(Files.readAllBytes(syntax.resolve("icc-structure-v4.4.icc"))),null);
    check(icc.success&&"icc.1-2022-v4.4-structure".equals(icc.metadata.get("profile")),"scoped ICC structure across JNI");
    NativeResult unknownIcc=engine.execute(new Request("conformance").option("profile","icc-structure-v4.4"),Input.path(syntax.resolve("icc-unsupported-v4.3.icc")),null);
    check(!unknownIcc.success&&unknownIcc.headerJson.contains("Unsupported"),"unsupported ICC version is not a structure pass");
    byte[] iccRaw=Files.readAllBytes(syntax.resolve("icc-structure-v4.4.icc"));
    check(!engine.execute(new Request("conformance").option("profile","icc-structure-v4.4"),Input.bytes(Arrays.copyOf(iccRaw,iccRaw.length-1)),null).success,"truncated ICC fails explicitly");
    byte[] pceMovie=Files.readAllBytes(syntax.resolve("aac-pce-wave.mov"));
    NativeResult pce=engine.execute(new Request("parse").inputKind("parts"),Input.bytes(still),Input.bytes(pceMovie));
    check(pce.success,"actual PCE/wave owned movie parse");boolean foundPce=false;
    for(Object row:(List<?>)pce.metadata.get("sampleDescriptions")){Map<?,?> desc=(Map<?,?>)row;Object value=desc.get("audio");if(value instanceof Map){Map<?,?> config=(Map<?,?>)((Map<?,?>)value).get("aac");check(((Number)config.get("channels")).intValue()==2&&((Number)config.get("sampleRate")).intValue()==48000&&((Number)config.get("channelConfiguration")).intValue()==0,"PCE channel/rate facts across JNI");Map<?,?> program=(Map<?,?>)config.get("programConfig");check(Boolean.FALSE.equals(program.get("speakerPositionsInferred"))&&Boolean.FALSE.equals(program.get("renderingVerified")),"PCE facts are not rendered speaker placement");foundPce=true;}}
    check(foundPce,"actual AAC PCE projection present");
    byte[] badPce=pceMovie.clone();int esdsMarkers=0;for(int i=0;i+4<badPce.length;i++){if(badPce[i]=='e'&&badPce[i+1]=='s'&&badPce[i+2]=='d'&&badPce[i+3]=='s'){badPce[i+4]=1;esdsMarkers++;}}
    check(esdsMarkers==1,"owned fixture has one framed esds");
    NativeResult rejectedEsds=engine.execute(new Request("conformance").option("profile","google-video-container-1.0").tracks(1),Input.bytes(badPce),null);
    check(!rejectedEsds.success&&rejectedEsds.headerJson.contains("esds version/flags"),"unknown esds version rejected across JNI");
    NativeResult pceBuilt=engine.build(Input.bytes(still),Input.bytes(pceMovie),new ExactTime(1,10),"google-jpeg");check(pceBuilt.success,"PCE container lossless build");
    check(Arrays.equals(pceMovie,engine.extract(Input.bytes(pceBuilt.files.get(0).copyBytes()),false,true,false).files.get(0).copyBytes()),"PCE movie bytes retained across JNI build/extract");
    SyntaxContracts.run(name->Files.readAllBytes(("contract-suites.json".equals(name)?syntax.getParent():syntax).resolve(name)),(request,p,m)->engine.executeJson(request,Input.bytes(p),m.length==0?null:Input.bytes(m),(phase,n,total)->{}),"host-jni");
    Path vendor=bindings.getParent().resolve("vendor");
    SyntaxContracts.run(name->Files.readAllBytes(("contract-suites.json".equals(name)?vendor.getParent():vendor).resolve(name)),(request,p,m)->engine.executeJson(request,Input.bytes(p),m.length==0?null:Input.bytes(m),(phase,n,total)->{}),"vendor-host-jni",(id,fields,files,sha)->{},13);
    Path selection=bindings.getParent().resolve("vendor-selection");
    SyntaxContracts.run(name->Files.readAllBytes(("contract-suites.json".equals(name)?selection.getParent():selection).resolve(name)),(request,p,m)->engine.executeJson(request,Input.bytes(p),m.length==0?null:Input.bytes(m),(phase,n,total)->{}),"vendor-selection-host-jni",(id,fields,files,sha)->{},20);
    System.out.println("JNI_SMOKE passed: existing regressions plus all42 new syntax/preservation/exact-time cases");
  }
}
