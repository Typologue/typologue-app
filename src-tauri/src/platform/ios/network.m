#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <Security/Security.h>

#include <arpa/inet.h>

enum DownloadStatus {
    DownloadSucceeded = 0,
    DownloadFailed = 1,
    DownloadTimedOut = 2,
    DownloadTooLarge = 3,
};

typedef void (^DownloadCompletion)(enum DownloadStatus, NSData *);

static nw_endpoint_t socketEndpoint(const char *address, uint16_t port) {
    struct sockaddr_in ipv4 = { .sin_len = sizeof(ipv4), .sin_family = AF_INET, .sin_port = htons(port) };
    if (inet_pton(AF_INET, address, &ipv4.sin_addr) == 1) {
        return nw_endpoint_create_address((const struct sockaddr *)&ipv4);
    }
    struct sockaddr_in6 ipv6 = { .sin6_len = sizeof(ipv6), .sin6_family = AF_INET6, .sin6_port = htons(port) };
    if (inet_pton(AF_INET6, address, &ipv6.sin6_addr) == 1) {
        return nw_endpoint_create_address((const struct sockaddr *)&ipv6);
    }
    return nil;
}

static nw_parameters_t httpsParameters(NSString *serverName, dispatch_queue_t queue) {
    return nw_parameters_create_secure_tcp(^(nw_protocol_options_t protocol) {
        sec_protocol_options_t tls = nw_tls_copy_sec_protocol_options(protocol);
        struct in_addr ipv4;
        struct in6_addr ipv6;
        const char *name = serverName.UTF8String;
        if (inet_pton(AF_INET, name, &ipv4) != 1 && inet_pton(AF_INET6, name, &ipv6) != 1) {
            sec_protocol_options_set_tls_server_name(tls, name);
        }
        sec_protocol_options_set_peer_authentication_required(tls, true);
        sec_protocol_options_set_min_tls_protocol_version(tls, tls_protocol_version_TLSv12);
        sec_protocol_options_add_tls_application_protocol(tls, "http/1.1");
        sec_protocol_options_set_verify_block(tls, ^(__unused sec_protocol_metadata_t metadata,
                                                    sec_trust_t peer,
                                                    sec_protocol_verify_complete_t complete) {
            SecTrustRef trust = sec_trust_copy_ref(peer);
            SecPolicyRef policy = SecPolicyCreateSSL(true, (__bridge CFStringRef)serverName);
            // The original hostname is independent of the resolved socket address.
            bool trusted = trust != NULL && policy != NULL &&
                SecTrustSetPolicies(trust, policy) == errSecSuccess &&
                SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess &&
                SecTrustEvaluateWithError(trust, NULL);
            if (policy != NULL) CFRelease(policy);
            if (trust != NULL) CFRelease(trust);
            complete(trusted);
        }, queue);
    }, NW_PARAMETERS_DEFAULT_CONFIGURATION);
}

static void readResponse(nw_connection_t connection, NSMutableData *response, size_t limit,
                         DownloadCompletion complete) {
    nw_connection_receive(connection, 1, 16384, ^(dispatch_data_t data,
                                                 __unused nw_content_context_t context,
                                                 bool finished, nw_error_t error) {
        if (error != nil) {
            complete(DownloadFailed, nil);
            return;
        }
        if (data != nil) {
            if (dispatch_data_get_size(data) > limit - response.length) {
                complete(DownloadTooLarge, nil);
                return;
            }
            dispatch_data_apply(data, ^bool(__unused dispatch_data_t region, __unused size_t offset,
                                            const void *bytes, size_t count) {
                [response appendBytes:bytes length:count];
                return true;
            });
        }
        if (finished) complete(DownloadSucceeded, response);
        else readResponse(connection, response, limit, complete);
    });
}

int32_t typologue_ios_http(const char *address, const char *serverName, uint16_t port, bool secure, const uint8_t *request,
                                     size_t requestLength, uint64_t timeoutMs, uint8_t *response,
                                     size_t limit, size_t *responseLength) {
    @autoreleasepool {
        nw_endpoint_t endpoint = socketEndpoint(address, port);
        NSString *host = [[NSString alloc] initWithUTF8String:serverName];
        if (endpoint == nil || host.length == 0) return DownloadFailed;

        dispatch_queue_t queue = dispatch_queue_create("org.typologue.public-https", DISPATCH_QUEUE_SERIAL);
        nw_parameters_t parameters = secure ? httpsParameters(host, queue) :
            nw_parameters_create_secure_tcp(NW_PARAMETERS_DISABLE_PROTOCOL, NW_PARAMETERS_DEFAULT_CONFIGURATION);
        if (parameters == nil) return DownloadFailed;
        nw_parameters_set_prefer_no_proxy(parameters, true);
        nw_parameters_set_attribution(parameters, nw_parameters_attribution_user);
        nw_connection_t connection = nw_connection_create(endpoint, parameters);
        if (connection == nil) return DownloadFailed;

        dispatch_data_t outgoing = dispatch_data_create(request, requestLength, queue, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block BOOL finished = NO;
        __block BOOL connected = NO;
        __block enum DownloadStatus status = DownloadFailed;
        __block NSData *packet = nil;
        DownloadCompletion complete = ^(enum DownloadStatus result, NSData *body) {
            if (finished) return;
            finished = YES;
            status = result;
            packet = body;
            dispatch_semaphore_signal(done);
        };

        __weak nw_connection_t weakConnection = connection;
        nw_connection_set_queue(connection, queue);
        nw_connection_set_state_changed_handler(connection, ^(nw_connection_state_t state, nw_error_t error) {
            if (finished) return;
            if (state == nw_connection_state_ready && !connected) {
                nw_connection_t live = weakConnection;
                if (live == nil) {
                    complete(DownloadFailed, nil);
                    return;
                }
                connected = YES;
                nw_connection_send(live, outgoing, NW_CONNECTION_DEFAULT_STREAM_CONTEXT, false, ^(nw_error_t sendError) {
                    if (sendError != nil) complete(DownloadFailed, nil);
                    else readResponse(live, [NSMutableData data], limit, complete);
                });
            } else if (state == nw_connection_state_failed || state == nw_connection_state_cancelled) {
                if (error != nil) {
                    NSLog(@"Public HTTPS connection failed (domain %d, code %d)",
                          nw_error_get_error_domain(error), nw_error_get_error_code(error));
                }
                complete(DownloadFailed, nil);
            }
        });

        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeoutMs * NSEC_PER_MSEC);
        if (timeoutMs > 5000) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), queue, ^{
                if (!connected) complete(DownloadFailed, nil);
            });
        }
        nw_connection_start(connection);
        long timedOut = dispatch_semaphore_wait(done, deadline);
        nw_connection_cancel(connection);
        if (timedOut != 0) return DownloadTimedOut;
        if (status == DownloadSucceeded) {
            if (packet.length > 0) memcpy(response, packet.bytes, packet.length);
            *responseLength = packet.length;
        }
        return status;
    }
}
