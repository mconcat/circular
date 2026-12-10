import type { Transport } from "@circular/protocol";
export { OWNER_LOCAL_SOCKET_NAME, OWNER_LOCAL_RESOURCE_CEILINGS } from './index.js';

/** A failure at the OwnerLocal boundary, before or during the byte stream. */
export declare class OwnerLocalTransportError extends Error {
  /** Names the exact refusal or failure. */
  readonly code: string;
}

/** The default queue limit, in complete envelopes, at which the socket pauses reading. */
export declare const DEFAULT_MAXIMUM_PENDING_FRAMES: number;

/** Names the socket to connect to and sets the transport's message and queue limits. */
export interface OwnerLocalOptions {
  /** Absolute path to the current user's `0700` directory containing the socket. */
  readonly root: string;
  /** Filename of the current user's `0600` socket inside the root. */
  readonly socketName: string;
  /** Maximum bytes per outgoing or reassembled message. Defaults to the profile limit, `OWNER_LOCAL_MAX_MESSAGE_BYTES`. */
  readonly maximumMessageBytes?: number;
  /** Pauses reads when this many complete envelopes are queued. Defaults to `DEFAULT_MAXIMUM_PENDING_FRAMES`. */
  readonly maximumPendingFrames?: number;
}

/** Checks endpoint ownership and mode, then connects. The transport sends envelopes as frames and reassembles incoming envelopes. */
export declare function connectOwnerLocal(
  options: OwnerLocalOptions,
): Promise<Transport<Uint8Array>>;

/**
 * The part of a connected byte stream this transport uses.
 *
 * Declared structurally rather than as an Actor socket type so that the framing can be driven
 * over any stream pair, which is what lets it be tested without a socket.
 */
export interface ByteStream {
  /** Registers a listener for `data`, `error`, or `close`. */
  on(event: string, listener: (...args: readonly never[]) => void): unknown;
  /** Pauses reads so additional data waits on the stream instead of accumulating in the transport's queue. */
  pause(): unknown;
  /** Resumes reading once the backlog has drained. */
  resume(): unknown;
  /** Writes bytes, reporting completion or failure to the callback. */
  write(bytes: Uint8Array, callback: (error?: Error | null) => void): unknown;
  /** Ends the stream, calling back when it has closed. */
  end(callback: () => void): unknown;
  /** Discards the stream without waiting for it to drain. */
  destroy(): unknown;
}

/** Wraps an already-connected byte stream as a frame transport. */
export declare function frameTransport(
  socket: ByteStream,
  options?: Pick<OwnerLocalOptions, "maximumMessageBytes" | "maximumPendingFrames"> & {
    /** Unsigned 32-bit channel ID written to each outgoing frame. Defaults to 0. */
    readonly channel?: number;
  },
): Transport<Uint8Array>;
