#import <AVFAudio/AVFAudio.h>
#import <UIKit/UIKit.h>

#include <string.h>

typedef NS_ENUM(int, SpeechStatus) {
    SpeechPending = -1,
    SpeechOK = 0,
    SpeechMissingVoice = 1,
    SpeechBusy = 2,
    SpeechTimeout = 3,
    SpeechBackground = 4,
    SpeechInvalid = 5,
};

static uint32_t language_bit(AVSpeechSynthesisVoice *voice) {
    if (![voice.identifier hasPrefix:@"com.apple."]) return 0;
    NSString *language = [[voice.language componentsSeparatedByString:@"-"] firstObject];
    if ([language isEqualToString:@"en"]) return 1;
    if ([language isEqualToString:@"ja"]) return 2;
    if ([language isEqualToString:@"ko"]) return 4;
    return 0;
}

uint32_t typologue_ios_voices(void) {
    @autoreleasepool {
        uint32_t available = 0;
        for (AVSpeechSynthesisVoice *voice in [AVSpeechSynthesisVoice speechVoices]) {
            available |= language_bit(voice);
        }
        return available;
    }
}

static AVSpeechSynthesisVoice *installed_voice(uint32_t language) {
    AVSpeechSynthesisVoice *selected = nil;
    for (AVSpeechSynthesisVoice *voice in [AVSpeechSynthesisVoice speechVoices]) {
        if (language_bit(voice) != language) continue;
        if (selected == nil || voice.quality > selected.quality ||
            (voice.quality == selected.quality &&
             [voice.identifier compare:selected.identifier options:NSLiteralSearch] == NSOrderedAscending)) {
            selected = voice;
        }
    }
    return selected;
}

@interface TypologueSpeechRequest : NSObject
@property(readonly) dispatch_semaphore_t done;
@property(readonly) NSMutableData *samples;
@property(readonly) uint32_t rate;
@property(atomic, readonly) SpeechStatus status;
@property(nonatomic, strong) AVSpeechSynthesizer *synthesizer;
- (instancetype)initWithLimit:(size_t)limit;
- (void)finish:(SpeechStatus)status;
- (void)acceptBuffer:(AVAudioBuffer *)buffer;
@end

@implementation TypologueSpeechRequest {
    size_t _limit;
    SpeechStatus _status;
    AVAudioConverter *_converter;
}

- (instancetype)initWithLimit:(size_t)limit {
    self = [super init];
    if (self) {
        _done = dispatch_semaphore_create(0);
        _samples = [NSMutableData data];
        _limit = limit;
        _status = SpeechPending;
    }
    return self;
}

- (SpeechStatus)status {
    @synchronized (self) {
        return _status;
    }
}

- (void)finish:(SpeechStatus)status {
    @synchronized (self) {
        if (_status != SpeechPending) return;
        _status = status;
        dispatch_semaphore_signal(_done);
    }
}

- (void)acceptBuffer:(AVAudioBuffer *)buffer {
    @synchronized (self) {
        if (_status != SpeechPending) return;
        if (![buffer isKindOfClass:[AVAudioPCMBuffer class]]) {
            [self finish:SpeechInvalid];
            return;
        }
        AVAudioPCMBuffer *pcm = (AVAudioPCMBuffer *)buffer;
        if (pcm.frameLength == 0) {
            [self finish:_samples.length > 0 ? SpeechOK : SpeechInvalid];
            return;
        }
        double rate = pcm.format.sampleRate;
        if (!(rate >= 8000 && rate <= 96000) || rate != (uint32_t)rate ||
            (_rate != 0 && rate != _rate) ||
            pcm.frameLength > (_limit - _samples.length) / sizeof(int16_t)) {
            [self finish:SpeechInvalid];
            return;
        }

        if (pcm.format.commonFormat == AVAudioPCMFormatInt16 && pcm.format.channelCount == 1 &&
            pcm.int16ChannelData != NULL) {
            [_samples appendBytes:pcm.int16ChannelData[0] length:pcm.frameLength * sizeof(int16_t)];
            _rate = (uint32_t)rate;
            return;
        }

        if (![_converter.inputFormat isEqual:pcm.format]) {
            AVAudioFormat *format = [[AVAudioFormat alloc] initWithCommonFormat:AVAudioPCMFormatInt16
                                                                    sampleRate:rate
                                                                      channels:1
                                                                   interleaved:YES];
            _converter = [[AVAudioConverter alloc] initFromFormat:pcm.format toFormat:format];
        }
        if (_converter == nil) {
            [self finish:SpeechInvalid];
            return;
        }
        AVAudioPCMBuffer *mono = [[AVAudioPCMBuffer alloc] initWithPCMFormat:_converter.outputFormat
                                                             frameCapacity:pcm.frameLength];
        if (mono == nil || ![_converter convertToBuffer:mono fromBuffer:pcm error:NULL] ||
            mono.int16ChannelData == NULL || mono.frameLength != pcm.frameLength) {
            [self finish:SpeechInvalid];
            return;
        }
        [_samples appendBytes:mono.int16ChannelData[0] length:mono.frameLength * sizeof(int16_t)];
        _rate = (uint32_t)rate;
    }
}
@end

// AVSpeechSynthesizer and the active request are owned by the main queue.
static TypologueSpeechRequest *activeSpeech;

static void release_request(TypologueSpeechRequest *request) {
    if (activeSpeech != request) return;
    activeSpeech = nil;
    if (request.status != SpeechOK) [request.synthesizer stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    request.synthesizer = nil;
}

static void begin_request(TypologueSpeechRequest *request, uint32_t language, NSString *text) {
    if (request.status != SpeechPending) return;
    if (UIApplication.sharedApplication.applicationState == UIApplicationStateBackground) {
        [request finish:SpeechBackground];
        return;
    }
    if (activeSpeech.status == SpeechPending) {
        [request finish:SpeechBusy];
        return;
    }
    if (activeSpeech != nil) release_request(activeSpeech);

    AVSpeechSynthesisVoice *voice = installed_voice(language);
    if (voice == nil) {
        [request finish:SpeechMissingVoice];
        return;
    }
    static dispatch_once_t observer;
    dispatch_once(&observer, ^{
        [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationDidEnterBackgroundNotification
                                                       object:nil
                                                        queue:NSOperationQueue.mainQueue
                                                   usingBlock:^(__unused NSNotification *note) {
            TypologueSpeechRequest *current = activeSpeech;
            [current finish:SpeechBackground];
            if (current != nil) release_request(current);
        }];
    });

    AVSpeechUtterance *utterance = [AVSpeechUtterance speechUtteranceWithString:text];
    utterance.voice = voice;
    request.synthesizer = [AVSpeechSynthesizer new];
    activeSpeech = request;
    __weak TypologueSpeechRequest *pending = request;
    [request.synthesizer writeUtterance:utterance toBufferCallback:^(AVAudioBuffer *buffer) {
        [pending acceptBuffer:buffer];
    }];
}

int typologue_ios_render(uint32_t language, const char *text, size_t textLength, uint8_t *pcm,
                         size_t limit, size_t *length, uint32_t *rate) {
    @autoreleasepool {
        if (NSThread.isMainThread) return SpeechInvalid;
        NSString *message = [[NSString alloc] initWithBytes:text length:textLength encoding:NSUTF8StringEncoding];
        if (message.length == 0) return SpeechInvalid;
        TypologueSpeechRequest *request = [[TypologueSpeechRequest alloc] initWithLimit:limit];
        dispatch_async(dispatch_get_main_queue(), ^{ begin_request(request, language, message); });
        if (dispatch_semaphore_wait(request.done, dispatch_time(DISPATCH_TIME_NOW, 12 * NSEC_PER_SEC)) != 0) {
            [request finish:SpeechTimeout];
        }
        SpeechStatus result = request.status;
        if (result == SpeechOK) {
            *length = request.samples.length;
            *rate = request.rate;
            memcpy(pcm, request.samples.bytes, *length);
        }
        dispatch_async(dispatch_get_main_queue(), ^{ release_request(request); });
        return result;
    }
}
