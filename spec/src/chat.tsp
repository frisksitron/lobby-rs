import "@typespec/http";
import "@typespec/openapi";
import "./models.tsp";

using TypeSpec.Http;
using TypeSpec.OpenAPI;

namespace Lobby;

model MessageEdit {
  /** Replacement Markdown content; length and nesting enforced by the domain layer. */
  content: string;
}

model ReactionSet {
  emoji: ReactionEmoji;
  active: boolean;
}

@route("/api/v1/messages")
@useAuth(BearerAuth)
interface MessagesMutations {
  @route("/{id}")
  @patch(#{ implicitOptionality: false })
  @operationId("editMessage")
  editMessage(@path id: MessageId, @body body: MessageEdit): NoContentResponse | ErrorEnvelope;

  @route("/{id}")
  @delete
  @operationId("deleteMessage")
  deleteMessage(@path id: MessageId): NoContentResponse | ErrorEnvelope;

  @route("/{id}/reactions")
  @put
  @operationId("setReaction")
  setReaction(@path id: MessageId, @body body: ReactionSet): NoContentResponse | ErrorEnvelope;

  /** Full-text search returning matches in descending `id` order (newest first), default limit 25, max 50. */
  @route("/search")
  @get
  @operationId("searchMessages")
  searchMessages(
    @query q: string,
    /** Exclusive upper bound (`id < before`). */
    @query before?: MessageId,
    @query limit?: uint8,
    @query author?: UserId,
  ): MessagePage | ErrorEnvelope;
}
