import AppKit
import ScreenCaptureKit
import CoreMedia

enum CaptureError: LocalizedError {
    case permissionDenied
    case displayNotFound

    var errorDescription: String? {
        switch self {
        case .permissionDenied: "画面収録の権限がありません。"
        case .displayNotFound: "対象のディスプレイが見つかりませんでした。"
        }
    }
}

/// 1つのディスプレイの映像を ScreenCaptureKit でライブ取得する。
/// 自アプリのウィンドウ（注釈・拡大鏡・ズーム）は除外する。
/// 購読者がいる間だけストリームを動かす。
final class ScreenCapturer: NSObject, SCStreamOutput, SCStreamDelegate {
    let displayID: CGDirectDisplayID
    let scaleFactor: CGFloat
    var onError: ((Error) -> Void)?

    private var stream: SCStream?
    private var subscribers: [ObjectIdentifier: (IOSurface) -> Void] = [:]
    private var generation = 0
    private var lastSurface: IOSurface?
    private let queue = DispatchQueue(label: "p4inter.capture", qos: .userInteractive)

    init(displayID: CGDirectDisplayID, scaleFactor: CGFloat) {
        self.displayID = displayID
        self.scaleFactor = scaleFactor
    }

    func subscribe(_ owner: AnyObject, handler: @escaping (IOSurface) -> Void) {
        let wasEmpty = subscribers.isEmpty
        subscribers[ObjectIdentifier(owner)] = handler
        if let s = lastSurface, !wasEmpty { handler(s) }
        if wasEmpty { start() }
    }

    func unsubscribe(_ owner: AnyObject) {
        guard subscribers.removeValue(forKey: ObjectIdentifier(owner)) != nil else { return }
        if subscribers.isEmpty { stop() }
    }

    private func start() {
        generation += 1
        let gen = generation
        lastSurface = nil

        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess()
            fail(CaptureError.permissionDenied, gen: gen)
            return
        }

        Task { @MainActor in
            do {
                let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
                guard gen == self.generation, !self.subscribers.isEmpty else { return }
                guard let display = content.displays.first(where: { $0.displayID == self.displayID }) else {
                    throw CaptureError.displayNotFound
                }
                let pid = ProcessInfo.processInfo.processIdentifier
                let filter: SCContentFilter
                let mine = content.applications.filter { $0.processID == pid }
                if mine.isEmpty {
                    let myWindows = content.windows.filter { $0.owningApplication?.processID == pid }
                    filter = SCContentFilter(display: display, excludingWindows: myWindows)
                } else {
                    filter = SCContentFilter(display: display, excludingApplications: mine, exceptingWindows: [])
                }

                let config = SCStreamConfiguration()
                config.width = Int((CGFloat(display.width) * self.scaleFactor).rounded())
                config.height = Int((CGFloat(display.height) * self.scaleFactor).rounded())
                config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
                config.pixelFormat = kCVPixelFormatType_32BGRA
                config.showsCursor = false
                config.queueDepth = 5

                let stream = SCStream(filter: filter, configuration: config, delegate: self)
                try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: self.queue)
                try await stream.startCapture()
                if gen == self.generation, !self.subscribers.isEmpty {
                    self.stream = stream
                } else {
                    try? await stream.stopCapture()
                }
            } catch {
                self.fail(error, gen: gen)
            }
        }
    }

    private func fail(_ error: Error, gen: Int) {
        DispatchQueue.main.async {
            guard gen == self.generation else { return }
            self.onError?(error)
        }
    }

    private func stop() {
        generation += 1
        lastSurface = nil
        if let s = stream {
            stream = nil
            Task { try? await s.stopCapture() }
        }
    }

    // MARK: - SCStreamOutput

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, sampleBuffer.isValid,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]],
              let statusRaw = attachments.first?[.status] as? Int,
              let status = SCFrameStatus(rawValue: statusRaw), status == .complete,
              let pixelBuffer = sampleBuffer.imageBuffer,
              let surfaceRef = CVPixelBufferGetIOSurface(pixelBuffer)?.takeUnretainedValue()
        else { return }
        let surface = unsafeBitCast(surfaceRef, to: IOSurface.self)
        DispatchQueue.main.async {
            guard self.stream === stream else { return }
            self.lastSurface = surface
            for handler in self.subscribers.values { handler(surface) }
        }
    }

    // MARK: - SCStreamDelegate

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        DispatchQueue.main.async {
            guard self.stream === stream else { return }
            self.stream = nil
            self.onError?(error)
        }
    }
}
