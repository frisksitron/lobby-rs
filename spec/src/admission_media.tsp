import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model UsernameChange {
  username: Username;
}

model OwnerTransfer {
  userId: UserId;
}

model MemberRemoved {
  userId: UserId;
}

model AccessRequestUpsert {
  request: AccessRequest;
}

model AccessRequestRemoved {
  id: AccessRequestId;
  outcome: AccessRequestOutcome;
  handledBy: UserId;
  handledAt: UnixMs;
}

model LobbyUpdate {
  lobby: LobbyInfo;
}

@route("/api/v1/users/me")
interface UsersMe {
  @patch(#{ implicitOptionality: false })
  @operationId("renameMe")
  renameMe(@body body: UsernameChange): User | ErrorEnvelope;

  @delete
  @operationId("leaveLobby")
  leaveLobby(): NoContentResponse | ErrorEnvelope;

  @route("/avatar")
  @put
  @operationId("setAvatar")
  setAvatar(
    @query name?: FileName,
    @header("content-type") contentType: "application/octet-stream",
    @body body: bytes,
  ): User | ErrorEnvelope;

  @route("/avatar")
  @delete
  @operationId("removeAvatar")
  removeAvatar(): User | ErrorEnvelope;
}

@route("/api/v1/lobby")
interface LobbyAdmin {
  @route("/owner")
  @post
  @operationId("transferOwnership")
  transferOwnership(@body body: OwnerTransfer): NoContentResponse | ErrorEnvelope;

  @route("/icon")
  @put
  @operationId("setLobbyIcon")
  setLobbyIcon(
    @query name?: FileName,
    @header("content-type") contentType: "application/octet-stream",
    @body body: bytes,
  ): LobbyInfo | ErrorEnvelope;

  @route("/icon")
  @delete
  @operationId("removeLobbyIcon")
  removeLobbyIcon(): LobbyInfo | ErrorEnvelope;
}

@route("/api/v1/access-requests/{id}")
interface AccessRequests {
  @route("/vouch")
  @post
  @operationId("vouchAccessRequest")
  vouchAccessRequest(@path id: AccessRequestId): NoContentResponse | ErrorEnvelope;

  @route("/decline")
  @post
  @operationId("declineAccessRequest")
  declineAccessRequest(@path id: AccessRequestId): NoContentResponse | ErrorEnvelope;
}

@route("/api/v1/members/{id}")
interface MembersAdmin {
  @route("/remove")
  @post
  @operationId("removeMember")
  removeMember(@path id: UserId): NoContentResponse | ErrorEnvelope;
}

@route("/api/v1/uploads")
interface Uploads {
  @post
  @operationId("uploadAttachment")
  uploadAttachment(
    @query name?: FileName,
    @header("content-type") contentType: "application/octet-stream",
    @body body: bytes,
  ): {
    @statusCode statusCode: 201;
    @body body: Attachment;
  } | ErrorEnvelope;
}

@route("/media/{id}")
interface Media {
  @get
  @operationId("getMedia")
  getMedia(@path id: BlobId, @query download?: string): {
    @statusCode statusCode: 200;
    @header("content-type") contentType: "application/octet-stream";
    @body body: bytes;
  } | ErrorEnvelope;

  @route("/preview")
  @get
  @operationId("getMediaPreview")
  getMediaPreview(@path id: BlobId): {
    @statusCode statusCode: 200;
    @header("content-type") contentType: "image/jpeg";
    @body body: bytes;
  } | ErrorEnvelope;
}
