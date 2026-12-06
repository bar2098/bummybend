import CoreVideo

/// Hands pictures from a camera or the video decoder to the core.
enum Frames {
    static func push(_ picture: CVPixelBuffer) {
        CVPixelBufferLockBaseAddress(picture, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(picture, .readOnly) }
        let (w, h) = (UInt32(CVPixelBufferGetWidth(picture)), UInt32(CVPixelBufferGetHeight(picture)))
        switch CVPixelBufferGetPixelFormatType(picture) {
        case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange:
            guard let y = CVPixelBufferGetBaseAddressOfPlane(picture, 0), let uv = CVPixelBufferGetBaseAddressOfPlane(picture, 1) else { return }
            let (yRow, uvRow) = (CVPixelBufferGetBytesPerRowOfPlane(picture, 0), CVPixelBufferGetBytesPerRowOfPlane(picture, 1))
            bummy_frame_nv12(y.assumingMemoryBound(to: UInt8.self), yRow * CVPixelBufferGetHeightOfPlane(picture, 0), yRow,
                             uv.assumingMemoryBound(to: UInt8.self), uvRow * CVPixelBufferGetHeightOfPlane(picture, 1), uvRow, w, h)
        case kCVPixelFormatType_32BGRA:
            guard let data = CVPixelBufferGetBaseAddress(picture) else { return }
            let row = CVPixelBufferGetBytesPerRow(picture)
            bummy_frame_bgra(data.assumingMemoryBound(to: UInt8.self), row * Int(h), row, w, h)
        default:
            break // Capture and Player ask for one of the two above
        }
    }
}
