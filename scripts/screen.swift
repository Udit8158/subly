// Reads and clicks what is on the screen, to test the app the way people use it.
//
//   swift scripts/screen.swift read picture.png           every text, and where (% across, % down)
//   swift scripts/screen.swift click picture.png "Update" click exactly that text
import CoreGraphics
import Foundation
import Vision

let arguments = CommandLine.arguments
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
try VNImageRequestHandler(url: URL(fileURLWithPath: arguments[2])).perform([request])
let texts = (request.results ?? []).compactMap { found in
    found.topCandidates(1).first.map { (words: $0.string, box: found.boundingBox) }
}

if arguments[1] == "read" {
    for text in texts {
        let across = Int((text.box.minX * 100).rounded())
        let down = Int(((1 - text.box.maxY) * 100).rounded())
        print("\(across)\t\(down)\t\(text.words)")
    }
} else {
    guard let target = texts.first(where: { $0.words == arguments[3] }) else {
        print("\"\(arguments[3])\" isn't on the screen")
        exit(1)
    }
    let screen = CGDisplayBounds(CGMainDisplayID())
    let point = CGPoint(x: target.box.midX * screen.width, y: (1 - target.box.midY) * screen.height)
    for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: .left)?
            .post(tap: .cghidEventTap)
        usleep(150_000)
    }
    print("clicked \"\(arguments[3])\" at \(Int(point.x)), \(Int(point.y))")
}
