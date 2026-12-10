#import <UIKit/UIKit.h>

extern void typologue_inference_lifecycle(int event);

void typologue_ios_watch_inference_lifecycle(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        [center addObserverForName:UIApplicationWillEnterForegroundNotification
                            object:nil queue:nil usingBlock:^(__unused NSNotification *note) {
            typologue_inference_lifecycle(0);
        }];
        [center addObserverForName:UIApplicationDidEnterBackgroundNotification
                            object:nil queue:nil usingBlock:^(__unused NSNotification *note) {
            typologue_inference_lifecycle(1);
        }];
        [center addObserverForName:UIApplicationDidReceiveMemoryWarningNotification
                            object:nil queue:nil usingBlock:^(__unused NSNotification *note) {
            typologue_inference_lifecycle(2);
        }];
    });
}
