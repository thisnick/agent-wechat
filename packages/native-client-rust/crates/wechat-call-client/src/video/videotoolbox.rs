//! Hardware H.264/H.265 encoding through Apple's VideoToolbox.
//!
//! FFmpeg can use VideoToolbox too, but returns each frame only after several more have been
//! encoded, about 200 ms at 15 fps. Called directly, the same hardware returns it in a few
//! milliseconds.

#![allow(non_upper_case_globals, non_snake_case)]

use super::CallVideoCodec;
use std::{
    ffi::c_void,
    ptr,
    sync::{Mutex, PoisonError},
};

type CFTypeRef = *const c_void;
type OSStatus = i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

const CMTIME_VALID: u32 = 1;
const CMTIME_INVALID: CMTime = CMTime {
    value: 0,
    timescale: 0,
    flags: 0,
    epoch: 0,
};
const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");
const CODEC_HEVC: u32 = u32::from_be_bytes(*b"hvc1");
/// Two-plane 4:2:0, video range.
const PIXEL_FORMAT_420V: i32 = i32::from_be_bytes(*b"420v");
const CF_NUMBER_SINT32: isize = 3;
const CF_NUMBER_DOUBLE: isize = 13;
const FRAME_DROPPED: u32 = 1 << 1;

type OutputCallback =
    extern "C" fn(*mut c_void, *mut c_void, OSStatus, info_flags: u32, sample: CFTypeRef);

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;
    fn CFRelease(value: CFTypeRef);
    fn CFNumberCreate(alloc: CFTypeRef, kind: isize, value: *const c_void) -> CFTypeRef;
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayCreate(
        alloc: CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFBooleanGetValue(value: CFTypeRef) -> u8;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: CFTypeRef;
    fn CVPixelBufferPoolCreatePixelBuffer(
        alloc: CFTypeRef,
        pool: CFTypeRef,
        buffer: *mut CFTypeRef,
    ) -> OSStatus;
    fn CVPixelBufferLockBaseAddress(buffer: CFTypeRef, flags: u64) -> OSStatus;
    fn CVPixelBufferUnlockBaseAddress(buffer: CFTypeRef, flags: u64) -> OSStatus;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: CFTypeRef, plane: usize) -> *mut u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: CFTypeRef, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(buffer: CFTypeRef, plane: usize) -> usize;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    static kCMSampleAttachmentKey_NotSync: CFTypeRef;
    fn CMSampleBufferGetDataBuffer(sample: CFTypeRef) -> CFTypeRef;
    fn CMSampleBufferGetFormatDescription(sample: CFTypeRef) -> CFTypeRef;
    fn CMSampleBufferGetSampleAttachmentsArray(sample: CFTypeRef, create: u8) -> CFTypeRef;
    fn CMBlockBufferGetDataLength(buffer: CFTypeRef) -> usize;
    fn CMBlockBufferCopyDataBytes(
        buffer: CFTypeRef,
        offset: usize,
        length: usize,
        destination: *mut u8,
    ) -> OSStatus;
    fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        description: CFTypeRef,
        index: usize,
        bytes: *mut *const u8,
        size: *mut usize,
        count: *mut usize,
        length_size: *mut i32,
    ) -> OSStatus;
    fn CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
        description: CFTypeRef,
        index: usize,
        bytes: *mut *const u8,
        size: *mut usize,
        count: *mut usize,
        length_size: *mut i32,
    ) -> OSStatus;
}

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    static kVTCompressionPropertyKey_RealTime: CFTypeRef;
    static kVTCompressionPropertyKey_AllowFrameReordering: CFTypeRef;
    static kVTCompressionPropertyKey_AverageBitRate: CFTypeRef;
    static kVTCompressionPropertyKey_DataRateLimits: CFTypeRef;
    static kVTCompressionPropertyKey_ExpectedFrameRate: CFTypeRef;
    static kVTCompressionPropertyKey_MaxKeyFrameInterval: CFTypeRef;
    static kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration: CFTypeRef;
    static kVTCompressionPropertyKey_ProfileLevel: CFTypeRef;
    static kVTProfileLevel_H264_High_AutoLevel: CFTypeRef;
    static kVTProfileLevel_HEVC_Main_AutoLevel: CFTypeRef;
    fn VTCompressionSessionCreate(
        alloc: CFTypeRef,
        width: i32,
        height: i32,
        codec: u32,
        specification: CFTypeRef,
        image_attributes: CFTypeRef,
        data_alloc: CFTypeRef,
        callback: OutputCallback,
        context: *mut c_void,
        session: *mut CFTypeRef,
    ) -> OSStatus;
    fn VTSessionSetProperty(session: CFTypeRef, key: CFTypeRef, value: CFTypeRef) -> OSStatus;
    fn VTCompressionSessionGetPixelBufferPool(session: CFTypeRef) -> CFTypeRef;
    fn VTCompressionSessionPrepareToEncodeFrames(session: CFTypeRef) -> OSStatus;
    fn VTCompressionSessionEncodeFrame(
        session: CFTypeRef,
        image: CFTypeRef,
        time: CMTime,
        duration: CMTime,
        properties: CFTypeRef,
        frame_context: *mut c_void,
        info_flags: *mut u32,
    ) -> OSStatus;
    fn VTCompressionSessionCompleteFrames(session: CFTypeRef, until: CMTime) -> OSStatus;
    fn VTCompressionSessionInvalidate(session: CFTypeRef);
}

/// A Core Foundation object this code owns.
struct Owned(CFTypeRef);

impl Owned {
    fn int(value: i32) -> Self {
        // SAFETY: `value` outlives the call, which copies it.
        Self(unsafe { CFNumberCreate(ptr::null(), CF_NUMBER_SINT32, ptr::from_ref(&value).cast()) })
    }

    fn double(value: f64) -> Self {
        // SAFETY: `value` outlives the call, which copies it.
        Self(unsafe { CFNumberCreate(ptr::null(), CF_NUMBER_DOUBLE, ptr::from_ref(&value).cast()) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this holds one reference, released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

/// Receives each encoded Annex-B frame, or the status of a failed one, on a VideoToolbox thread.
type FrameSink = Box<dyn FnMut(Result<Vec<u8>, i32>) + Send>;

struct CallbackContext {
    codec: CallVideoCodec,
    /// Empty once the encoder is dropped.
    sink: Mutex<Option<FrameSink>>,
}

/// One VideoToolbox compression session.
pub(super) struct HardwareEncoder {
    session: Owned,
    context: *mut CallbackContext,
    width: usize,
    height: usize,
    fps: u8,
    next_frame: i64,
}

impl HardwareEncoder {
    /// Open a low-delay session that sends a keyframe with parameter sets every second.
    pub(super) fn new(
        codec: CallVideoCodec,
        (width, height): (usize, usize),
        fps: u8,
        kbps: u32,
        sink: FrameSink,
    ) -> Result<Self, String> {
        let codec_type = match codec {
            CallVideoCodec::H264 => CODEC_H264,
            CallVideoCodec::H265 => CODEC_HEVC,
            CallVideoCodec::Jpeg => return Err("VideoToolbox: unsupported codec".into()),
        };
        let dimensions = i32::try_from(width).ok().zip(i32::try_from(height).ok());
        let Some((w, h)) = dimensions else {
            return Err("VideoToolbox: invalid size".into());
        };
        let pixel_format = Owned::int(PIXEL_FORMAT_420V);
        // SAFETY: one key and one value, both valid for the call; the dictionary retains them.
        let attributes = Owned(unsafe {
            CFDictionaryCreate(
                ptr::null(),
                &kCVPixelBufferPixelFormatTypeKey,
                &pixel_format.0,
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        });
        let context = Box::into_raw(Box::new(CallbackContext {
            codec,
            sink: Mutex::new(Some(sink)),
        }));
        let mut session = ptr::null();
        // SAFETY: `context` stays allocated until `Drop` has invalidated the session, after
        // which no callback runs.
        let status = unsafe {
            VTCompressionSessionCreate(
                ptr::null(),
                w,
                h,
                codec_type,
                ptr::null(),
                attributes.0,
                ptr::null(),
                on_encoded,
                context.cast(),
                &mut session,
            )
        };
        if status != 0 || session.is_null() {
            // SAFETY: no session took the context, so this is its only owner.
            drop(unsafe { Box::from_raw(context) });
            return Err(format!("VideoToolbox: session not created ({status})"));
        }
        let encoder = Self {
            session: Owned(session),
            context,
            width,
            height,
            fps,
            next_frame: 0,
        };
        encoder.configure(codec, kbps)?;
        Ok(encoder)
    }

    fn configure(&self, codec: CallVideoCodec, kbps: u32) -> Result<(), String> {
        let kbps = i32::try_from(kbps).unwrap_or(i32::MAX / 1000);
        let fps = Owned::int(i32::from(self.fps));
        let bitrate = Owned::int(kbps.saturating_mul(1000));
        // At most 1.5 times the bitrate in any second.
        let limit_bytes = Owned::double(f64::from(kbps) * 1000.0 * 1.5 / 8.0);
        let limit_seconds = Owned::double(1.0);
        let limit = [limit_bytes.0, limit_seconds.0];
        // SAFETY: every key and value is a valid Core Foundation object for these calls, and
        // the session retains what it keeps.
        unsafe {
            let limits = Owned(CFArrayCreate(
                ptr::null(),
                limit.as_ptr(),
                2,
                &kCFTypeArrayCallBacks,
            ));
            let profile = match codec {
                CallVideoCodec::H264 => kVTProfileLevel_H264_High_AutoLevel,
                _ => kVTProfileLevel_HEVC_Main_AutoLevel,
            };
            let set = |key, value| VTSessionSetProperty(self.session.0, key, value);
            // Reordered frames would be both late and unreadable for the peer.
            let status = set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                kCFBooleanFalse,
            );
            if status != 0 {
                return Err(format!("VideoToolbox: frame order not set ({status})"));
            }
            let status = set(kVTCompressionPropertyKey_AverageBitRate, bitrate.0);
            if status != 0 {
                return Err(format!("VideoToolbox: bitrate not set ({status})"));
            }
            let status = set(kVTCompressionPropertyKey_MaxKeyFrameInterval, fps.0);
            if status != 0 {
                return Err(format!(
                    "VideoToolbox: keyframe interval not set ({status})"
                ));
            }
            // Not every encoder has these.
            set(kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
            set(kVTCompressionPropertyKey_ProfileLevel, profile);
            set(kVTCompressionPropertyKey_ExpectedFrameRate, fps.0);
            set(kVTCompressionPropertyKey_DataRateLimits, limits.0);
            // Counts skipped pictures too.
            set(
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
                limit_seconds.0,
            );
            let status = VTCompressionSessionPrepareToEncodeFrames(self.session.0);
            if status != 0 {
                return Err(format!("VideoToolbox: not ready to encode ({status})"));
            }
        }
        Ok(())
    }

    /// Encode one I420 picture. The result goes to the sink, normally a few milliseconds later.
    pub(super) fn encode(&mut self, i420: &[u8]) -> Result<(), String> {
        let luma = self.width * self.height;
        if i420.len() != luma * 3 / 2 {
            return Err("VideoToolbox: wrong picture size".into());
        }
        let mut buffer = ptr::null();
        // SAFETY: the pool belongs to the session and may be null, which this call rejects.
        let status = unsafe {
            CVPixelBufferPoolCreatePixelBuffer(
                ptr::null(),
                VTCompressionSessionGetPixelBufferPool(self.session.0),
                &mut buffer,
            )
        };
        if status != 0 || buffer.is_null() {
            return Err(format!("VideoToolbox: no picture buffer ({status})"));
        }
        let buffer = Owned(buffer);
        self.fill(&buffer, i420)?;
        let time = CMTime {
            value: self.next_frame,
            timescale: i32::from(self.fps),
            flags: CMTIME_VALID,
            epoch: 0,
        };
        self.next_frame += 1;
        // SAFETY: the session is open, and retains the buffer while it needs it.
        let status = unsafe {
            VTCompressionSessionEncodeFrame(
                self.session.0,
                buffer.0,
                time,
                CMTime { value: 1, ..time },
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("VideoToolbox: frame not encoded ({status})"))
        }
    }

    /// Copy an I420 picture into a two-plane buffer.
    fn fill(&self, buffer: &Owned, i420: &[u8]) -> Result<(), String> {
        let luma = self.width * self.height;
        let (y, chroma) = i420.split_at(luma);
        let (u, v) = chroma.split_at(luma / 4);
        // SAFETY: the buffer stays locked while its planes are written, and each row written
        // is checked to fit within the plane's stride and height.
        unsafe {
            let status = CVPixelBufferLockBaseAddress(buffer.0, 0);
            if status != 0 {
                return Err(format!("VideoToolbox: picture not locked ({status})"));
            }
            let planes = [
                (
                    CVPixelBufferGetBaseAddressOfPlane(buffer.0, 0),
                    CVPixelBufferGetBytesPerRowOfPlane(buffer.0, 0),
                ),
                (
                    CVPixelBufferGetBaseAddressOfPlane(buffer.0, 1),
                    CVPixelBufferGetBytesPerRowOfPlane(buffer.0, 1),
                ),
            ];
            let fits = planes
                .iter()
                .all(|(base, stride)| !base.is_null() && *stride >= self.width)
                && CVPixelBufferGetHeightOfPlane(buffer.0, 0) >= self.height
                && CVPixelBufferGetHeightOfPlane(buffer.0, 1) >= self.height / 2;
            if fits {
                for (row, source) in y.chunks_exact(self.width).enumerate() {
                    let target = planes[0].0.add(row * planes[0].1);
                    ptr::copy_nonoverlapping(source.as_ptr(), target, self.width);
                }
                let half = self.width / 2;
                for (row, (u, v)) in u.chunks_exact(half).zip(v.chunks_exact(half)).enumerate() {
                    let target = std::slice::from_raw_parts_mut(
                        planes[1].0.add(row * planes[1].1),
                        self.width,
                    );
                    for (pair, (u, v)) in target.chunks_exact_mut(2).zip(u.iter().zip(v)) {
                        pair[0] = *u;
                        pair[1] = *v;
                    }
                }
            }
            CVPixelBufferUnlockBaseAddress(buffer.0, 0);
            if fits {
                Ok(())
            } else {
                Err("VideoToolbox: unexpected picture layout".into())
            }
        }
    }
}

impl Drop for HardwareEncoder {
    fn drop(&mut self) {
        // SAFETY: the context is only freed below, after the session has ended.
        let sink = unsafe { &(*self.context).sink };
        drop(sink.lock().unwrap_or_else(PoisonError::into_inner).take());
        let closing = Closing {
            session: Owned(std::mem::replace(&mut self.session.0, ptr::null())),
            context: self.context,
        };
        // Ending a session waits for the hardware. Don't make a call that is ending wait too.
        // If no thread starts, the session ends here instead.
        let _ = std::thread::Builder::new()
            .name("wx-call-vt-close".into())
            .spawn(move || drop(closing));
    }
}

/// A session and its context on the way out.
struct Closing {
    session: Owned,
    context: *mut CallbackContext,
}

// SAFETY: VideoToolbox sessions may be used from any thread, and the context is `Send`.
unsafe impl Send for Closing {}

impl Drop for Closing {
    fn drop(&mut self) {
        // SAFETY: once every frame has completed and the session is invalidated, no callback
        // runs, so this is the context's only owner. If the frames did not complete, a late
        // callback could still use the context, so it is left allocated.
        unsafe {
            let status = VTCompressionSessionCompleteFrames(self.session.0, CMTIME_INVALID);
            VTCompressionSessionInvalidate(self.session.0);
            if status == 0 {
                drop(Box::from_raw(self.context));
            }
        }
    }
}

extern "C" fn on_encoded(
    context: *mut c_void,
    _frame: *mut c_void,
    status: OSStatus,
    info_flags: u32,
    sample: CFTypeRef,
) {
    // SAFETY: the context outlives the session, and is only shared here.
    let context = unsafe { &*context.cast::<CallbackContext>() };
    let result = if status != 0 {
        Err(status)
    } else if sample.is_null() || info_flags & FRAME_DROPPED != 0 {
        // The encoder skipped this picture to stay in time; later frames don't need it.
        return;
    } else {
        // SAFETY: the sample is valid for the duration of the callback.
        unsafe { annexb_frame(context.codec, sample) }
    };
    let mut sink = context.sink.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sink) = sink.as_mut() {
        sink(result);
    }
}

/// Copy an encoded sample out as Annex B, with parameter sets before a keyframe.
///
/// # Safety
/// `sample` must be a valid `CMSampleBuffer` from a session of `codec`.
unsafe fn annexb_frame(codec: CallVideoCodec, sample: CFTypeRef) -> Result<Vec<u8>, i32> {
    const START_CODE: [u8; 4] = [0, 0, 0, 1];
    const BAD_SAMPLE: i32 = -1;
    let data = CMSampleBufferGetDataBuffer(sample);
    if data.is_null() {
        return Err(BAD_SAMPLE);
    }
    let mut payload = vec![0; CMBlockBufferGetDataLength(data)];
    let status = CMBlockBufferCopyDataBytes(data, 0, payload.len(), payload.as_mut_ptr());
    if status != 0 {
        return Err(status);
    }
    let mut out = Vec::with_capacity(payload.len() + 256);
    if is_keyframe(sample) {
        let description = CMSampleBufferGetFormatDescription(sample);
        if description.is_null() {
            return Err(BAD_SAMPLE);
        }
        let parameter_set = match codec {
            CallVideoCodec::H264 => CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
            _ => CMVideoFormatDescriptionGetHEVCParameterSetAtIndex,
        };
        let mut index = 0;
        loop {
            let (mut bytes, mut size, mut count) = (ptr::null(), 0, 0);
            let status = parameter_set(
                description,
                index,
                &mut bytes,
                &mut size,
                &mut count,
                ptr::null_mut(),
            );
            if status != 0 || bytes.is_null() {
                return Err(if status == 0 { BAD_SAMPLE } else { status });
            }
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(std::slice::from_raw_parts(bytes, size));
            index += 1;
            if index >= count {
                break;
            }
        }
    }
    // Units arrive with a four-byte length each.
    let mut rest = payload.as_slice();
    while let Some((length, tail)) = rest.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some((unit, tail)) = tail.split_at_checked(length) else {
            return Err(BAD_SAMPLE);
        };
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(unit);
        rest = tail;
    }
    if rest.is_empty() {
        Ok(out)
    } else {
        Err(BAD_SAMPLE)
    }
}

/// # Safety
/// `sample` must be a valid `CMSampleBuffer`.
unsafe fn is_keyframe(sample: CFTypeRef) -> bool {
    let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, 0);
    if attachments.is_null() || CFArrayGetCount(attachments) == 0 {
        return true;
    }
    let not_sync = CFDictionaryGetValue(
        CFArrayGetValueAtIndex(attachments, 0),
        kCMSampleAttachmentKey_NotSync,
    );
    not_sync.is_null() || CFBooleanGetValue(not_sync) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    const SIZE: (usize, usize) = (480, 640);

    fn picture(shift: usize) -> Vec<u8> {
        let (width, height) = SIZE;
        let mut out = Vec::with_capacity(width * height * 3 / 2);
        for y in 0..height {
            out.extend((0..width).map(|x| ((x * 3 + y + shift * 7) & 127) as u8 + 60));
        }
        out.resize(width * height * 3 / 2, 128);
        out
    }

    /// Types of the units in an Annex-B frame that uses four-byte start codes.
    fn unit_types(codec: CallVideoCodec, frame: &[u8]) -> Vec<u8> {
        frame
            .windows(5)
            .filter(|w| w[..4] == [0, 0, 0, 1])
            .map(|w| match codec {
                CallVideoCodec::H264 => w[4] & 0x1f,
                _ => (w[4] >> 1) & 0x3f,
            })
            .collect()
    }

    /// Each picture is pushed only after the frame before it came out.
    #[test]
    fn each_frame_comes_out_before_the_next_goes_in() {
        for (codec, config, keyframe) in [
            (CallVideoCodec::H264, &[7, 8][..], 5..=5),
            (CallVideoCodec::H265, &[32, 33, 34][..], 16..=21),
        ] {
            let (tx, rx) = mpsc::channel();
            let mut encoder = HardwareEncoder::new(
                codec,
                SIZE,
                15,
                500,
                Box::new(move |result| {
                    let _ = tx.send(result);
                }),
            )
            .unwrap();
            let started = Instant::now();
            for i in 0..31 {
                encoder.encode(&picture(i)).unwrap();
                let frame = rx
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|_| panic!("{codec:?} held back frame {i}"))
                    .unwrap();
                let types = unit_types(codec, &frame);
                let is_keyframe = types.iter().any(|t| keyframe.contains(t));
                assert_eq!(is_keyframe, i % 15 == 0, "{codec:?} frame {i}: {types:?}");
                if is_keyframe {
                    assert!(types.starts_with(config), "{codec:?} frame {i}: {types:?}");
                }
            }
            println!("{codec:?}: 31 frames in {:?}", started.elapsed());
            drop(encoder);
            assert!(matches!(
                rx.try_recv(),
                Err(mpsc::TryRecvError::Disconnected)
            ));
        }
    }

    #[test]
    fn unusable_input_is_an_error() {
        let sink = || -> FrameSink { Box::new(|_| {}) };
        assert!(HardwareEncoder::new(CallVideoCodec::Jpeg, SIZE, 15, 500, sink()).is_err());
        assert!(HardwareEncoder::new(CallVideoCodec::H264, (0, 0), 15, 500, sink()).is_err());
        let mut encoder =
            HardwareEncoder::new(CallVideoCodec::H264, SIZE, 15, 500, sink()).unwrap();
        assert!(encoder.encode(&[0; 10]).is_err());
    }
}
